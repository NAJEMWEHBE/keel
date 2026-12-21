use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;
use keel_core::{SensorState, SkinPack};
use keel_render::KeelSession;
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

            let renderer = KeelRenderer::new(device, queue, format, w, h, &session.world);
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
                    self.renderer.render_to_view(&view, session);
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
        let skin = skin_json
            .and_then(|s| SkinPack::from_json_str(s).ok())
            .unwrap_or_default();
        Self {
            session: KeelSession::new(skin),
            width: width.max(1),
            height: height.max(1),
            #[cfg(target_os = "android")]
            render_host: None,
        }
    }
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
    let json_opt = if skin_json.is_null() {
        None
    } else {
        env.get_string(&skin_json)
            .ok()
            .map(|s| s.to_string_lossy().into_owned())
    };
    let app = Box::new(Mutex::new(AndroidAppHandle::new(
        width.max(1) as u32,
        height.max(1) as u32,
        json_opt.as_deref(),
    )));
    Box::into_raw(app) as jlong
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
    let name = if sensor_name.is_null() {
        String::new()
    } else {
        env.get_string(&sensor_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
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
}
