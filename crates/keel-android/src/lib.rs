use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use keel_core::{SensorState, SkinPack};
use keel_render::KeelSession;
use std::path::Path;
use std::sync::Mutex;

#[cfg(target_os = "android")]
mod android_surface {
    use keel_render::{KeelRenderer, KeelSession};
    use raw_window_handle::{
        AndroidDisplayHandle, AndroidNdkWindowHandle, DisplayHandle, HandleError, HasDisplayHandle,
        HasWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle,
    };
    use std::ptr::NonNull;

    pub struct NativeWindowWrapper {
        ptr: NonNull<ndk_sys::ANativeWindow>,
    }

    impl NativeWindowWrapper {
        pub unsafe fn from_surface(
            env: *mut jni::sys::JNIEnv,
            surface: jni::sys::jobject,
        ) -> Option<Self> {
            let raw = unsafe {
                ndk_sys::ANativeWindow_fromSurface(env as *mut _, surface as *mut _)
            };
            NonNull::new(raw).map(|ptr| Self { ptr })
        }
    }

    impl Drop for NativeWindowWrapper {
        fn drop(&mut self) {
            unsafe {
                ndk_sys::ANativeWindow_release(self.ptr.as_ptr());
            }
        }
    }

    impl HasWindowHandle for NativeWindowWrapper {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let handle = AndroidNdkWindowHandle::new(self.ptr.cast());
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AndroidNdk(handle)) })
        }
    }

    impl HasDisplayHandle for NativeWindowWrapper {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(unsafe {
                DisplayHandle::borrow_raw(RawDisplayHandle::Android(AndroidDisplayHandle::new()))
            })
        }
    }

    pub struct AndroidRenderHost {
        // Drop order matters: surface drops before native window is released.
        renderer: KeelRenderer,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
        _window: Box<NativeWindowWrapper>,
    }

    impl AndroidRenderHost {
        pub unsafe fn create(
            env: *mut jni::sys::JNIEnv,
            surface_obj: jni::sys::jobject,
            width: u32,
            height: u32,
            session: &KeelSession,
        ) -> Option<Self> {
            let window = Box::new(unsafe { NativeWindowWrapper::from_surface(env, surface_obj)? });
            let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
                ..Default::default()
            });
            let raw_display = window.display_handle().ok()?.as_raw();
            let raw_window = window.window_handle().ok()?.as_raw();
            let surface = unsafe {
                instance
                    .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                        raw_display_handle: raw_display,
                        raw_window_handle: raw_window,
                    })
                    .ok()?
            };

            let adapter = pollster::block_on(instance.request_adapter(
                &wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: Some(&surface),
                    force_fallback_adapter: false,
                },
            ))?;

            let (device, queue) = pollster::block_on(adapter.request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("keel-android-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                        .using_resolution(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            ))
            .ok()?;

            let caps = surface.get_capabilities(&adapter);
            let format = caps
                .formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .unwrap_or(caps.formats[0]);
            let w = width.max(1);
            let h = height.max(1);
            let config = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: w,
                height: h,
                present_mode: wgpu::PresentMode::AutoVsync,
                alpha_mode: caps.alpha_modes[0],
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            };
            surface.configure(&device, &config);

            let renderer = KeelRenderer::antialiased(&adapter, device, queue, format, w, h, &session.world);
            Some(Self {
                renderer,
                surface,
                config,
                _window: window,
            })
        }

        pub fn render(&mut self, session: &KeelSession) {
            match self.surface.get_current_texture() {
                Ok(frame) => {
                    let view = frame
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    self.renderer.render_scene(&view, session);
                    frame.present();
                }
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    self.surface
                        .configure(self.renderer.device(), &self.config);
                }
                Err(_) => {}
            }
        }
    }
}

pub struct AndroidAppHandle {
    pub session: KeelSession,
    pub width: u32,
    pub height: u32,
    #[cfg(target_os = "android")]
    pub render_host: Option<android_surface::AndroidRenderHost>,
}

impl AndroidAppHandle {
    pub fn new(width: u32, height: u32, skin_json: Option<&str>) -> Self {
        let (skin, skin_warning) = parse_skin_with_warning(skin_json);
        let mut session = KeelSession::new(skin);
        if let Some(warning) = skin_warning {
            eprintln!("{warning}");
            session.disable_prizes(warning);
        }
        Self::from_session(width, height, session)
    }

    /// A kiosk handle persisted in `<files_dir>/keel.db`, with the sculpted
    /// zone models read from `models_dir`. If the database cannot be opened
    /// the kiosk still runs (in memory) and the reason is kept in
    /// `session.storage_warnings`.
    pub fn with_storage(
        width: u32,
        height: u32,
        skin_json: Option<&str>,
        files_dir: &Path,
        models_dir: Option<&Path>,
    ) -> Self {
        Self::with_storage_opt(width, height, skin_json, Some(files_dir), models_dir)
    }

    /// Like [`Self::with_storage`], also handling a missing/empty `files_dir`
    /// by running without lasting storage and keeping prizes disabled.
    pub fn with_storage_opt(
        width: u32,
        height: u32,
        skin_json: Option<&str>,
        files_dir: Option<&Path>,
        models_dir: Option<&Path>,
    ) -> Self {
        let (skin, skin_warning) = parse_skin_with_warning(skin_json);
        let mut session = match files_dir {
            Some(dir) => match KeelSession::with_storage(skin.clone(), models_dir, dir) {
                Ok(session) => session,
                Err(e) => {
                    let mut session = KeelSession::with_assets(skin, models_dir);
                    session.disable_prizes(keel_render::storage::staff_error_label(
                        "storage disabled",
                        e,
                    ));
                    session
                }
            },
            None => {
                let mut session = KeelSession::with_assets(skin, models_dir);
                session.disable_prizes("storage disabled: no files directory".into());
                session
            }
        };
        if let Some(warning) = skin_warning {
            eprintln!("{warning}");
            session.disable_prizes(warning);
        }
        Self::from_session(width, height, session)
    }

    fn from_session(width: u32, height: u32, session: KeelSession) -> Self {
        Self {
            session,
            width: width.max(1),
            height: height.max(1),
            #[cfg(target_os = "android")]
            render_host: None,
        }
    }

    /// Writes the staff reports; returns the summary JSON path.
    pub fn export_reports(&self) -> Result<String, String> {
        self.session
            .export_staff_reports()
            .map(|paths| paths.summary_json.to_string_lossy().into_owned())
    }
}

/// Parses a skin JSON string, falling back to the default skin on error so
/// the screen never goes blank. Returns only a safe field-and-rule refusal
/// reason for staff (never skin values), while callers log the full error.
pub fn parse_skin_with_warning(skin_json: Option<&str>) -> (SkinPack, Option<String>) {
    match skin_json {
        None => (SkinPack::default(), None),
        Some(raw) => match SkinPack::from_json_str(raw) {
            Ok(skin) => (skin, None),
            Err(e) => {
                eprintln!("SKIN REFUSED: {e}");
                let reason = keel_core::skin::skin_refusal_reason(raw, &e);
                (SkinPack::default(), Some(format!("SKIN REFUSED: {reason}")))
            }
        },
    }
}

fn read_jstring(env: &mut JNIEnv, value: &JString) -> Option<String> {
    if value.is_null() {
        return None;
    }
    env.get_string(value)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
}

fn with_handle<F: FnOnce(&mut AndroidAppHandle)>(handle: jlong, f: F) {
    if handle == 0 {
        return;
    }
    let mutex = unsafe { &*(handle as *const Mutex<AndroidAppHandle>) };
    if let Ok(mut guard) = mutex.lock() {
        f(&mut guard);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeCreate(
    mut env: JNIEnv,
    _class: JClass,
    width: jint,
    height: jint,
    skin_json: JString,
) -> jlong {
    let json_opt = read_jstring(&mut env, &skin_json);
    let app = Box::new(Mutex::new(AndroidAppHandle::new(
        width.max(1) as u32,
        height.max(1) as u32,
        json_opt.as_deref(),
    )));
    Box::into_raw(app) as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeCreateWithStorage(
    mut env: JNIEnv,
    _class: JClass,
    width: jint,
    height: jint,
    skin_json: JString,
    files_dir: JString,
    models_dir: JString,
) -> jlong {
    let skin = read_jstring(&mut env, &skin_json);
    let files = read_jstring(&mut env, &files_dir).filter(|d| !d.is_empty());
    let models = read_jstring(&mut env, &models_dir).filter(|d| !d.is_empty());
    let (w, h) = (width.max(1) as u32, height.max(1) as u32);
    let handle = AndroidAppHandle::with_storage_opt(
        w,
        h,
        skin.as_deref(),
        files.as_deref().map(Path::new),
        models.as_deref().map(Path::new),
    );
    Box::into_raw(Box::new(Mutex::new(handle))) as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeOverlay(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    width: jint,
    height: jint,
) -> jstring {
    let mut commands = None;
    with_handle(handle, |app| {
        commands = Some(app.session.overlay_commands(width.max(1) as u32, height.max(1) as u32));
    });
    commands.and_then(|s| env.new_string(s).ok()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Writes the staff reports to `<filesDir>/reports/`. Returns the summary
/// JSON path, or `null` when there is no storage or the export failed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeExportReports(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let mut result = None;
    with_handle(handle, |app| result = app.export_reports().ok());
    match result.and_then(|path| env.new_string(path).ok()) {
        Some(s) => s.into_raw(),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeSetSurface(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    surface: JObject,
    width: jint,
    height: jint,
) {
    with_handle(handle, |app| {
        app.width = width.max(1) as u32;
        app.height = height.max(1) as u32;
        #[cfg(target_os = "android")]
        {
            app.render_host = None;
            if !surface.is_null() {
                app.render_host = unsafe {
                    android_surface::AndroidRenderHost::create(
                        env.get_raw(),
                        surface.as_raw(),
                        app.width,
                        app.height,
                        &app.session,
                    )
                };
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (&env, &surface);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeClearSurface(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    with_handle(handle, |app| {
        #[cfg(target_os = "android")]
        {
            app.render_host = None;
        }
        #[cfg(not(target_os = "android"))]
        let _ = app;
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeTickAndRender(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    now_ms: jlong,
) {
    with_handle(handle, |app| {
        app.session.tick(now_ms.max(0) as u64);
        #[cfg(target_os = "android")]
        if let Some(host) = &mut app.render_host {
            host.render(&app.session);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeOnCscPacket(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    flags: jint,
    cumulative_crank_revs: jint,
    last_crank_event_time_1024: jint,
    now_ms: jlong,
) {
    with_handle(handle, |app| {
        app.session.on_csc_packet(
            (flags & 0xFF) as u8,
            (cumulative_crank_revs & 0xFFFF) as u16,
            (last_crank_event_time_1024 & 0xFFFF) as u16,
            now_ms.max(0) as u64,
        );
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeOnButton(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    button_code: jint,
    pressed: jboolean,
    _now_ms: jlong,
) {
    with_handle(handle, |app| {
        app.session.on_button(button_code, pressed != 0);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeOnSensorState(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    state_code: jint,
    sensor_name: JString,
) {
    let name = read_jstring(&mut env, &sensor_name).unwrap_or_default();
    with_handle(handle, |app| {
        app.session
            .on_sensor_state(SensorState::from_code(state_code), name);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_keel_android_KeelNative_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut Mutex<AndroidAppHandle>));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_handle_processes_csc_and_buttons_without_panic() {
        let mut handle = AndroidAppHandle::new(2160, 3840, None);
        handle
            .session
            .on_sensor_state(SensorState::Connected, "S3-TEST".into());
        handle.session.on_csc_packet(0x02, 10, 1024, 1_000);
        handle.session.on_csc_packet(0x02, 11, 2048, 2_000);
        handle.session.tick(2_016);
        assert_eq!(handle.session.current_rpm_x10, 600);
    }

    #[test]
    fn storage_handle_persists_into_files_dir_and_exports_reports() {
        let files = std::env::temp_dir().join(format!("keel-android-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&files);
        let models = files.join("models");
        std::fs::create_dir_all(&models).unwrap();
        {
            let handle = AndroidAppHandle::with_storage(1080, 1920, Some("not json"), &files, Some(&models));
            assert!(handle.session.has_storage(), "{:?}", handle.session.storage_warnings);
            assert!(files.join("keel.db").exists());
            let summary = handle.export_reports().unwrap();
            assert!(Path::new(&summary).starts_with(files.join("reports")));
            assert!(Path::new(&summary).exists());
        }
        let plain = AndroidAppHandle::new(1080, 1920, None);
        assert!(plain.export_reports().is_err(), "nativeCreate keeps the in-memory session");
        let _ = std::fs::remove_dir_all(&files);
    }

    #[test]
    fn unusable_files_dir_degrades_to_an_in_memory_kiosk() {
        let blocker = std::env::temp_dir().join(format!("keel-android-blocker-{}", std::process::id()));
        std::fs::write(&blocker, b"a file, not a folder").unwrap();
        let handle = AndroidAppHandle::with_storage(1080, 1920, None, &blocker.join("files"), None);
        assert!(!handle.session.has_storage());
        assert!(handle.session.storage_warnings[0].starts_with("storage disabled"));
        let _ = std::fs::remove_file(&blocker);
    }
}
