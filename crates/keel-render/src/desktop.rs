use crate::renderer::{
    KeelRenderer, KeelSession, BUTTON_LANG_TOGGLE, BUTTON_LEFT, BUTTON_OK_BOOST, BUTTON_RIGHT,
    BUTTON_STAFF_MENU,
};
use keel_core::SkinPack;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

pub struct DesktopConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub autopedal_rpm_x10: u64,
    pub skin: SkinPack,
    pub models_dir: Option<PathBuf>,
    /// Folder for the SQLite kiosk database (`keel.db`) and staff reports.
    /// `None` keeps every ride in memory only.
    pub data_dir: Option<PathBuf>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            title: "keel — Portrait Preview".into(),
            width: 540,
            height: 960,
            autopedal_rpm_x10: 0,
            skin: SkinPack::default(),
            models_dir: None,
            data_dir: None,
        }
    }
}

struct ActiveWindow<'a> {
    window: Arc<Window>,
    surface: wgpu::Surface<'a>,
    config: wgpu::SurfaceConfiguration,
    renderer: KeelRenderer,
}

struct DesktopApp {
    cfg: DesktopConfig,
    session: KeelSession,
    started: Instant,
    active: Option<ActiveWindow<'static>>,
}

impl ApplicationHandler for DesktopApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.active.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(&self.cfg.title)
            .with_inner_size(LogicalSize::new(self.cfg.width, self.cfg.height));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("create surface");

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("wgpu adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("keel-desktop-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .expect("wgpu device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let w = size.width.max(1);
        let h = size.height.max(1);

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

        let renderer = KeelRenderer::new(device, queue, format, w, h, &self.session.world);
        self.active = Some(ActiveWindow {
            window,
            surface,
            config,
            renderer,
        });
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(active) = &mut self.active {
                    let w = new_size.width.max(1);
                    let h = new_size.height.max(1);
                    active.config.width = w;
                    active.config.height = h;
                    active
                        .surface
                        .configure(active.renderer.device(), &active.config);
                    active.renderer.resize(w, h);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::Escape if pressed => event_loop.exit(),
                        KeyCode::Space | KeyCode::KeyW if pressed => {
                            self.session.simulated_rpm_x10 = 920;
                        }
                        KeyCode::Digit1
                        | KeyCode::Numpad1
                        | KeyCode::Enter
                        | KeyCode::NumpadEnter => {
                            self.session.on_button(BUTTON_OK_BOOST, pressed);
                        }
                        KeyCode::ArrowLeft => self.session.on_button(BUTTON_LEFT, pressed),
                        KeyCode::ArrowRight => self.session.on_button(BUTTON_RIGHT, pressed),
                        KeyCode::KeyL => self.session.on_button(BUTTON_LANG_TOGGLE, pressed),
                        KeyCode::KeyM => self.session.on_button(BUTTON_STAFF_MENU, pressed),
                        KeyCode::KeyR if pressed => self.session.engine.reset(),
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let now_ms = self.started.elapsed().as_millis() as u64;
                self.session.tick(now_ms);
                if let Some(active) = &mut self.active {
                    match active.surface.get_current_texture() {
                        Ok(frame) => {
                            let view = frame
                                .texture
                                .create_view(&wgpu::TextureViewDescriptor::default());
                            active.renderer.render_to_view(&view, &self.session);
                            frame.present();
                        }
                        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                            active
                                .surface
                                .configure(active.renderer.device(), &active.config);
                        }
                        Err(_) => {}
                    }
                    active.window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(active) = &self.active {
            active.window.request_redraw();
        }
    }
}

pub fn run_desktop(cfg: DesktopConfig) -> Result<(), String> {
    let mut session = match &cfg.data_dir {
        Some(dir) => KeelSession::with_storage(cfg.skin.clone(), cfg.models_dir.as_deref(), dir)?,
        None => KeelSession::with_assets(cfg.skin.clone(), cfg.models_dir.as_deref()),
    };
    if let Some(problem) = session.world.problem.take_if(|p| p.starts_with("scene.json: ")) {
        return Err(problem);
    }
    session.autopedal_rpm_x10 = cfg.autopedal_rpm_x10;
    let event_loop = EventLoop::new().map_err(|e| format!("event loop error: {e}"))?;
    let mut app = DesktopApp {
        cfg,
        session,
        started: Instant::now(),
        active: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("run_app error: {e}"))
}
