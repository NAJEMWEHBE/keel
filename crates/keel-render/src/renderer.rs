use crate::text::{format_sensor_label, CairoHudCanvas, HudSnapshot};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use keel_core::{
    CadenceTracker, Language, PbrPrimitiveMesh, RideEngine, RideState, SensorState, SkinPack,
    TextureData, Vertex, WorldScene,
};
use std::path::Path;
use wgpu::util::DeviceExt;

pub const BUTTON_OK_BOOST: i32 = 1;
pub const BUTTON_LEFT: i32 = 2;
pub const BUTTON_RIGHT: i32 = 3;
pub const BUTTON_STAFF_MENU: i32 = 4;
pub const BUTTON_LANG_TOGGLE: i32 = 5;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    fog_color: [f32; 4],
    sky_fog_color: [f32; 4],
    light_dir_boost: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    emissive_and_metal: [f32; 4],
    roughness_and_flags: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FxVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
    material_bg: wgpu::BindGroup,
    static_instances: Option<(wgpu::Buffer, u32)>,
}

/// Complete game session state driven identically on Windows, macOS, Linux, and Android.
pub struct KeelSession {
    pub skin: SkinPack,
    pub language: Language,
    pub engine: RideEngine,
    pub cadence: CadenceTracker,
    pub world: WorldScene,
    pub sensor_state: SensorState,
    pub sensor_name: String,
    pub staff_menu_open: bool,
    pub autopedal_rpm_x10: u64,
    pub simulated_rpm_x10: u64,
    pub last_tick_ms: Option<u64>,
    pub elapsed_wall_sec: f32,
    pub countdown_ms: u64,
    pub finish_hold_ms: u64,
    pub attract_t: f32,
    pub prop_angle_rad: f32,
    pub current_rpm_x10: u64,
    pub boost_fov_blend: f32,
}

impl KeelSession {
    pub fn new(skin: SkinPack) -> Self {
        Self::with_world(skin.clone(), WorldScene::build_deep_sea(&skin))
    }

    pub fn with_assets(skin: SkinPack, models_dir: Option<&Path>) -> Self {
        let world = WorldScene::build_with_assets(&skin, models_dir);
        Self::with_world(skin, world)
    }

    pub fn with_world(skin: SkinPack, world: WorldScene) -> Self {
        let language = skin.default_language;
        let (stocked, prize) = if let Some(tier) = skin.prize_tiers.first() {
            (
                tier.stock > 0,
                keel_core::PrizeSlot::new(tier.stock, tier.has_cap, tier.day_limit),
            )
        } else {
            (false, keel_core::PrizeSlot::new(0, false, 0))
        };
        let engine = RideEngine::new(
            keel_core::brain::DEFAULT_TRACK_LENGTH_MM,
            keel_core::brain::DEFAULT_MAX_BOOSTS,
            stocked,
            prize,
        );
        Self {
            skin,
            language,
            engine,
            cadence: CadenceTracker::new(),
            world,
            sensor_state: SensorState::Searching,
            sensor_name: String::new(),
            staff_menu_open: false,
            autopedal_rpm_x10: 0,
            simulated_rpm_x10: 0,
            last_tick_ms: None,
            elapsed_wall_sec: 0.0,
            countdown_ms: 0,
            finish_hold_ms: 0,
            attract_t: 0.05,
            prop_angle_rad: 0.0,
            current_rpm_x10: 0,
            boost_fov_blend: 0.0,
        }
    }

    pub fn on_csc_packet(&mut self, flags: u8, revs: u16, time_1024: u16, now_ms: u64) {
        if (flags & keel_core::csc::CSC_FLAG_CRANK_REV) != 0 {
            self.cadence.on_crank_sample(revs, time_1024, now_ms);
        }
    }

    pub fn on_sensor_state(&mut self, state: SensorState, name: String) {
        self.sensor_state = state;
        self.sensor_name = name;
    }

    pub fn on_button(&mut self, button_code: i32, pressed: bool) {
        if !pressed {
            return;
        }
        match button_code {
            BUTTON_OK_BOOST => match self.engine.state {
                RideState::Attract => {
                    let sensor_ready =
                        self.sensor_state != SensorState::Sleeping || self.autopedal_rpm_x10 > 0;
                    self.engine.start(sensor_ready);
                    if self.engine.state == RideState::Countdown {
                        self.countdown_ms = 2_400;
                    }
                }
                RideState::Ride => {
                    self.engine.try_boost();
                }
                RideState::Finish => {
                    self.engine.reset();
                }
                _ => {}
            },
            BUTTON_LANG_TOGGLE => {
                self.language = self.language.toggle();
            }
            BUTTON_STAFF_MENU => {
                self.staff_menu_open = !self.staff_menu_open;
            }
            BUTTON_LEFT | BUTTON_RIGHT if self.engine.state == RideState::Attract => {
                self.language = self.language.toggle();
            }
            _ => {}
        }
    }

    pub fn tick(&mut self, now_ms: u64) {
        let dt_ms = match self.last_tick_ms {
            Some(prev) => now_ms.saturating_sub(prev).clamp(1, 100),
            None => 16,
        };
        self.last_tick_ms = Some(now_ms);
        let dt_s = dt_ms as f32 * 0.001;
        self.elapsed_wall_sec += dt_s;

        let ble_rpm = self.cadence.current_rpm_x10(now_ms);
        let rpm_x10 = ble_rpm.max(self.autopedal_rpm_x10).max(self.simulated_rpm_x10);
        self.current_rpm_x10 = rpm_x10;
        self.simulated_rpm_x10 = self.simulated_rpm_x10.saturating_sub(dt_ms / 2);

        let spin_rate = 2.6
            + (rpm_x10 as f32 / 100.0) * 2.2
            + if self.engine.boost_active_ms > 0 { 12.0 } else { 0.0 };
        self.prop_angle_rad = (self.prop_angle_rad + spin_rate * dt_s) % std::f32::consts::TAU;

        // Smooth 180 ms boost FOV easing (Astra spec: 54° -> 64°)
        let target_blend = if self.engine.boost_active_ms > 0 { 1.0 } else { 0.0 };
        let step = (dt_s / 0.18).min(1.0);
        self.boost_fov_blend += (target_blend - self.boost_fov_blend) * step;

        match self.engine.state {
            RideState::Attract => {
                self.attract_t = (self.attract_t + dt_s * 0.016) % 0.92;
                if rpm_x10 >= 150 {
                    self.engine.start(true);
                    self.countdown_ms = 2_400;
                }
            }
            RideState::WakeWait => {
                self.engine.step_tick(dt_ms, rpm_x10);
                if self.engine.state == RideState::Countdown {
                    self.countdown_ms = 2_400;
                }
            }
            RideState::Countdown => {
                if self.countdown_ms <= dt_ms {
                    self.countdown_ms = 0;
                    self.engine.begin_ride();
                } else {
                    self.countdown_ms -= dt_ms;
                }
            }
            RideState::Ride => {
                self.engine.step_tick(dt_ms, rpm_x10);
                if self.engine.state == RideState::Finish {
                    self.finish_hold_ms = 10_000;
                    if let Some(tier) = self.skin.prize_tiers.first()
                        && (self.engine.stocked || self.engine.prize.has_cap)
                        && self.engine.elapsed_ms <= tier.max_time_ms
                    {
                        self.engine.try_award_prize();
                    }
                }
            }
            RideState::Finish => {
                if self.finish_hold_ms <= dt_ms {
                    self.engine.reset();
                } else {
                    self.finish_hold_ms -= dt_ms;
                }
            }
        }
    }

    pub fn active_progress(&self) -> f32 {
        match self.engine.state {
            RideState::Attract | RideState::WakeWait => self.attract_t,
            RideState::Countdown => 0.01,
            RideState::Ride => self.engine.progress_fraction().clamp(0.01, 0.995),
            RideState::Finish => 0.985,
        }
    }
}

pub struct KeelRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_3d: wgpu::RenderPipeline,
    pipeline_fx: wgpu::RenderPipeline,
    pipeline_hud: wgpu::RenderPipeline,
    camera_buf: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    dynamic_instance_buf: wgpu::Buffer,
    fx_vertex_buf: wgpu::Buffer,
    fx_vertex_count: u32,
    hud_bgl: wgpu::BindGroupLayout,
    hud_sampler: wgpu::Sampler,
    hud_tex: wgpu::Texture,
    hud_bg: wgpu::BindGroup,
    hud_canvas: CairoHudCanvas,
    meshes: Vec<GpuMesh>,
    depth_view: wgpu::TextureView,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

impl KeelRenderer {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        world: &WorldScene,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);

        let shader_3d = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel3d-pbr-ocean"),
            source: wgpu::ShaderSource::Wgsl(include_str!("keel3d.wgsl").into()),
        });
        let shader_fx = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel-water-fx"),
            source: wgpu::ShaderSource::Wgsl(include_str!("water_fx.wgsl").into()),
        });
        let shader_hud = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel-hud-cairo"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hud2d.wgsl").into()),
        });

        let camera_uniform = CameraUniform {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 0.0, 0.0],
            fog_color: [0.01, 0.05, 0.11, 0.65],
            sky_fog_color: [0.04, 0.16, 0.28, 0.010],
            light_dir_boost: [0.22, 0.96, 0.18, 0.0],
        };
        let camera_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-camera-ubo"),
            contents: bytemuck::bytes_of(&camera_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-camera-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("keel-camera-bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buf.as_entire_binding(),
            }],
        });

        let mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-mat-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let mat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("keel-mat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let pipeline_layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-3d-layout"),
            bind_group_layouts: &[&camera_bgl, &mat_bgl],
            push_constant_ranges: &[],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 12, shader_location: 1, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 24, shader_location: 2, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 40, shader_location: 3, format: wgpu::VertexFormat::Float32x2 },
                wgpu::VertexAttribute { offset: 48, shader_location: 4, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 60, shader_location: 5, format: wgpu::VertexFormat::Float32 },
            ],
        };

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 6, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 16, shader_location: 7, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 32, shader_location: 8, format: wgpu::VertexFormat::Float32x4 },
                wgpu::VertexAttribute { offset: 48, shader_location: 9, format: wgpu::VertexFormat::Float32x4 },
            ],
        };

        let pipeline_3d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-3d-pbr-pipeline"),
            layout: Some(&pipeline_layout_3d),
            vertex: wgpu::VertexState {
                module: &shader_3d,
                entry_point: Some("vs_main"),
                buffers: &[vertex_layout, instance_layout],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_3d,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let pipeline_layout_fx = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-fx-layout"),
            bind_group_layouts: &[&camera_bgl],
            push_constant_ranges: &[],
        });

        let pipeline_fx = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-water-fx-pipeline"),
            layout: Some(&pipeline_layout_fx),
            vertex: wgpu::VertexState {
                module: &shader_fx,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FxVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { offset: 0, shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
                        wgpu::VertexAttribute { offset: 12, shader_location: 1, format: wgpu::VertexFormat::Float32x2 },
                        wgpu::VertexAttribute { offset: 20, shader_location: 2, format: wgpu::VertexFormat::Float32x4 },
                    ],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_fx,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let hud_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-hud-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let hud_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("keel-hud-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout_hud = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-hud-layout"),
            bind_group_layouts: &[&hud_bgl],
            push_constant_ranges: &[],
        });
        let pipeline_hud = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-hud-pipeline"),
            layout: Some(&pipeline_layout_hud),
            vertex: wgpu::VertexState {
                module: &shader_hud,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader_hud,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let meshes = upload_world_meshes(&device, &queue, &mat_bgl, &mat_sampler, world);
        let fx_verts = build_volumetric_shafts(world);
        let fx_vertex_count = fx_verts.len() as u32;
        let fx_vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-fx-vbo"),
            contents: bytemuck::cast_slice(&fx_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let dynamic_instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-dyn-instances"),
            size: (std::mem::size_of::<InstanceRaw>() * 8) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (hud_tex, hud_bg) = create_hud_texture(&device, &hud_bgl, &hud_sampler, width, height);
        let depth_view = create_depth_view(&device, width, height);

        Self {
            device,
            queue,
            pipeline_3d,
            pipeline_fx,
            pipeline_hud,
            camera_buf,
            camera_bind_group,
            dynamic_instance_buf,
            fx_vertex_buf,
            fx_vertex_count,
            hud_bgl,
            hud_sampler,
            hud_tex,
            hud_bg,
            hud_canvas: CairoHudCanvas::new(width, height),
            meshes,
            depth_view,
            width,
            height,
            format,
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.depth_view = create_depth_view(&self.device, w, h);
            let (tex, bg) = create_hud_texture(&self.device, &self.hud_bgl, &self.hud_sampler, w, h);
            self.hud_tex = tex;
            self.hud_bg = bg;
            self.hud_canvas.resize(w, h);
        }
    }

    pub fn render_to_view(&mut self, target_view: &wgpu::TextureView, session: &KeelSession) {
        let progress = session.active_progress();
        let frame = session.world.track.sample_frame(progress);

        let fov_deg = 54.0 + session.boost_fov_blend * 10.0;
        let aspect = self.width as f32 / self.height as f32;

        // Astra chase camera: 18° above stern, hull ~38% of portrait width
        let cam_pos = frame.position - frame.forward * 8.8 + frame.up * 2.9;
        let cam_target = frame.position + frame.forward * 14.5 + frame.up * 0.25;
        let view = Mat4::look_at_rh(cam_pos, cam_target, Vec3::Y);
        let proj = Mat4::perspective_rh(fov_deg.to_radians(), aspect, 0.25, 320.0);
        let view_proj = proj * view;

        let fog = lerp_rgb(
            session.skin.surface_water_color,
            session.skin.abyss_water_color,
            progress,
        );
        let sky_fog = [
            (fog[0] * 1.45 + 0.02).min(0.32),
            (fog[1] * 1.55 + 0.06).min(0.55),
            (fog[2] * 1.45 + 0.10).min(0.68),
        ];
        let caustic_strength = (1.0 - progress * 0.72).clamp(0.18, 1.0);
        let fog_density = 0.0085 + progress * 0.0055;

        let ubo = CameraUniform {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [cam_pos.x, cam_pos.y, cam_pos.z, session.elapsed_wall_sec],
            fog_color: [fog[0], fog[1], fog[2], caustic_strength],
            sky_fog_color: [sky_fog[0], sky_fog[1], sky_fog[2], fog_density],
            light_dir_boost: [0.22, 0.96, 0.16, session.boost_fov_blend],
        };
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&ubo));

        // Hero submarine + twin impellers spun cleanly around each duct's own local pivot + boost wake
        let sub_model = frame.model_matrix(Vec3::ONE);
        let boost_active = session.engine.boost_active_ms > 0;
        let plume_scale = if boost_active {
            Vec3::new(1.0, 1.0, 1.0)
        } else {
            Vec3::ZERO
        };
        let plume_model = sub_model * Mat4::from_scale(plume_scale);

        let mut dyn_instances = [InstanceRaw {
            model: Mat4::IDENTITY.to_cols_array_2d(),
        }; 8];
        dyn_instances[0] = InstanceRaw {
            model: sub_model.to_cols_array_2d(),
        };
        dyn_instances[1] = InstanceRaw {
            model: plume_model.to_cols_array_2d(),
        };
        for (idx, rotor) in session.world.rotor_meshes.iter().take(6).enumerate() {
            let local_spin = Mat4::from_translation(rotor.pivot)
                * Mat4::from_rotation_z(session.prop_angle_rad * rotor.spin_dir)
                * Mat4::from_translation(-rotor.pivot);
            dyn_instances[2 + idx] = InstanceRaw {
                model: (sub_model * local_spin).to_cols_array_2d(),
            };
        }
        self.queue
            .write_buffer(&self.dynamic_instance_buf, 0, bytemuck::cast_slice(&dyn_instances));

        // Update crisp native Cairo Arabic RTL + English HUD texture if changed
        let snap = build_hud_snapshot(session, self.width, self.height);
        if let Some(rgba) = self.hud_canvas.update(&snap) {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.hud_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.width * 4),
                    rows_per_image: Some(self.height),
                },
                wgpu::Extent3d {
                    width: self.width,
                    height: self.height,
                    depth_or_array_layers: 1,
                },
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("keel-frame-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-3d-pbr-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: fog[0] as f64,
                            g: fog[1] as f64,
                            b: fog[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(&self.pipeline_3d);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);

            for mesh in &self.meshes {
                if let Some((inst_buf, inst_count)) = &mesh.static_instances
                    && *inst_count > 0
                    && mesh.index_count > 0
                {
                    pass.set_bind_group(1, &mesh.material_bg, &[]);
                    pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
                    pass.set_vertex_buffer(1, inst_buf.slice(..));
                    pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..*inst_count);
                }
            }

            let inst_stride = std::mem::size_of::<InstanceRaw>() as u64;
            for &mesh_id in &session.world.sub_mesh_ids {
                draw_dynamic_mesh(&mut pass, &self.meshes, mesh_id, &self.dynamic_instance_buf, 0, inst_stride);
            }
            for (idx, rotor) in session.world.rotor_meshes.iter().take(6).enumerate() {
                draw_dynamic_mesh(
                    &mut pass,
                    &self.meshes,
                    rotor.mesh_id,
                    &self.dynamic_instance_buf,
                    2 + idx as u64,
                    inst_stride,
                );
            }
            draw_dynamic_mesh(
                &mut pass,
                &self.meshes,
                session.world.plume_mesh_id,
                &self.dynamic_instance_buf,
                1,
                inst_stride,
            );

            // Volumetric underwater light shafts
            if self.fx_vertex_count > 0 {
                pass.set_pipeline(&self.pipeline_fx);
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
                pass.set_vertex_buffer(0, self.fx_vertex_buf.slice(..));
                pass.draw(0..self.fx_vertex_count, 0..1);
            }
        }

        // Single-draw crisp native 4K Cairo RTL HUD overlay
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-hud-cairo-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline_hud);
            pass.set_bind_group(0, &self.hud_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Headless GPU render-to-PNG for automated screenshot proof and CI verification.
    pub fn render_headless_png(session: &KeelSession, width: u32, height: u32, out_path: &Path) -> Result<(), String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| "No wgpu adapter available".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("keel-headless-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|e| format!("request_device failed: {e}"))?;

        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = Self::new(device, queue, format, width, height, &session.world);

        let tex = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("keel-offscreen-color"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.render_to_view(&view, session);

        let unpadded_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = unpadded_row.div_ceil(align) * align;

        let readback = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-readback"),
            size: (padded_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("keel-copy-encoder"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        renderer.queue.submit(std::iter::once(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        renderer.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("readback recv failed: {e}"))?
            .map_err(|e| format!("readback map failed: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height as usize {
            let start = row * padded_row as usize;
            pixels.extend_from_slice(&mapped[start..start + unpadded_row as usize]);
        }
        drop(mapped);
        readback.unmap();

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let file = std::fs::File::create(out_path).map_err(|e| format!("create png failed: {e}"))?;
        let mut png_enc = png::Encoder::new(file, width, height);
        png_enc.set_color(png::ColorType::Rgba);
        png_enc.set_depth(png::BitDepth::Eight);
        let mut writer = png_enc
            .write_header()
            .map_err(|e| format!("png header failed: {e}"))?;
        writer
            .write_image_data(&pixels)
            .map_err(|e| format!("png write failed: {e}"))?;
        Ok(())
    }
}

fn draw_dynamic_mesh<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    meshes: &'a [GpuMesh],
    mesh_id: usize,
    dyn_buf: &'a wgpu::Buffer,
    slot: u64,
    stride: u64,
) {
    if let Some(mesh) = meshes.get(mesh_id)
        && mesh.index_count > 0
    {
        pass.set_bind_group(1, &mesh.material_bg, &[]);
        pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
        pass.set_vertex_buffer(1, dyn_buf.slice((slot * stride)..((slot + 1) * stride)));
        pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
    }
}

fn build_hud_snapshot(session: &KeelSession, width: u32, height: u32) -> HudSnapshot {
    let prog = session.active_progress();
    let zone_idx = session.engine.zone_index(session.skin.zones.len().max(1));
    let is_ar = session.language == Language::Ar;
    HudSnapshot {
        width,
        height,
        language: session.language,
        state: session.engine.state,
        brand: if is_ar {
            session.skin.brand_ar.clone()
        } else {
            session.skin.brand_en.clone()
        },
        title: if is_ar {
            session.skin.title_ar.clone()
        } else {
            session.skin.title_en.clone()
        },
        subtitle: if is_ar {
            session.skin.subtitle_ar.clone()
        } else {
            session.skin.subtitle_en.clone()
        },
        zone_label: session.skin.zone_label(zone_idx, session.language).to_string(),
        kmh: session.engine.speed_kmh().round() as u32,
        depth_m: (prog * 1200.0).round() as u32,
        progress_milli: (prog * 1000.0).round() as u32,
        boost_charge_pct: ((session.engine.boost_charge * 100) / 1000) as u32,
        boost_active: session.engine.boost_active_ms > 0,
        boosts_left: session.engine.max_boosts.saturating_sub(session.engine.boosts_used) as u32,
        countdown_sec: ((session.countdown_ms / 800) + 1) as u32,
        finish_cs: (session.engine.elapsed_ms / 10) as u32,
        rank: session.engine.last_finish_rank.unwrap_or(1) as u32,
        sensor_label: format_sensor_label(session.sensor_state, &session.sensor_name, session.language),
        staff_open: session.staff_menu_open,
        rides_count: session.engine.completed_rides,
        prize_left: session.engine.prize.left_for_slot(session.engine.stocked),
    }
}

fn build_volumetric_shafts(world: &WorldScene) -> Vec<FxVertex> {
    let mut verts = Vec::new();
    let shafts = 18usize;
    for i in 0..shafts {
        let t = (i as f32 + 0.5) / shafts as f32;
        let frame = world.track.sample_frame(t);
        let side = if i % 2 == 0 { -4.5 } else { 4.5 };
        let top = frame.position + frame.right * (side + 2.5) + Vec3::Y * 22.0;
        let bot = frame.position + frame.right * (side - 3.5) - Vec3::Y * 14.0;
        let half_top = frame.right * 2.2;
        let half_bot = frame.right * 5.2;
        let alpha = (0.14 * (1.0 - t * 0.55)).max(0.03);
        let col = [0.42, 0.78, 0.96, alpha];

        let p0 = (top - half_top).to_array();
        let p1 = (top + half_top).to_array();
        let p2 = (bot + half_bot).to_array();
        let p3 = (bot - half_bot).to_array();
        verts.extend_from_slice(&[
            FxVertex { pos: p0, uv: [0.0, 0.0], color: col },
            FxVertex { pos: p1, uv: [1.0, 0.0], color: col },
            FxVertex { pos: p2, uv: [1.0, 1.0], color: col },
            FxVertex { pos: p0, uv: [0.0, 0.0], color: col },
            FxVertex { pos: p2, uv: [1.0, 1.0], color: col },
            FxVertex { pos: p3, uv: [0.0, 1.0], color: col },
        ]);
    }
    verts
}

fn upload_world_meshes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mat_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    world: &WorldScene,
) -> Vec<GpuMesh> {
    let default_white = TextureData::solid([255, 255, 255, 255]);
    let default_normal = TextureData::solid([128, 128, 255, 255]);
    let default_black = TextureData::solid([0, 0, 0, 255]);

    world
        .meshes
        .iter()
        .enumerate()
        .map(|(mesh_id, prim)| {
            let instances: Vec<InstanceRaw> = world
                .static_instances
                .iter()
                .filter(|inst| inst.mesh_id == mesh_id)
                .map(|inst| InstanceRaw {
                    model: inst.model.to_cols_array_2d(),
                })
                .collect();
            upload_single_pbr_mesh(
                device,
                queue,
                mat_bgl,
                sampler,
                prim,
                &instances,
                &default_white,
                &default_normal,
                &default_black,
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn upload_single_pbr_mesh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mat_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    prim: &PbrPrimitiveMesh,
    instances: &[InstanceRaw],
    default_white: &TextureData,
    default_normal: &TextureData,
    default_black: &TextureData,
) -> GpuMesh {
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-vbo"),
        contents: bytemuck::cast_slice(&prim.mesh.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-ibo"),
        contents: bytemuck::cast_slice(&prim.mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let base_view = upload_texture(
        device,
        queue,
        prim.material.base_color_tex.as_ref().unwrap_or(default_white),
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    let norm_view = upload_texture(
        device,
        queue,
        prim.material.normal_tex.as_ref().unwrap_or(default_normal),
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let emis_view = upload_texture(
        device,
        queue,
        prim.material.emissive_tex.as_ref().unwrap_or(default_black),
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );

    let mat_ubo = MaterialUniform {
        base_color: prim.material.base_color_factor,
        emissive_and_metal: [
            prim.material.emissive_factor[0],
            prim.material.emissive_factor[1],
            prim.material.emissive_factor[2],
            prim.material.metallic_factor,
        ],
        roughness_and_flags: [
            prim.material.roughness_factor,
            if prim.material.normal_tex.is_some() { 1.0 } else { 0.0 },
            if prim.material.emissive_tex.is_some() { 1.0 } else { 0.0 },
            0.0,
        ],
    };
    let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mat-ubo"),
        contents: bytemuck::bytes_of(&mat_ubo),
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let material_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("keel-mat-bg"),
        layout: mat_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: mat_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&base_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&norm_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&emis_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    });

    let static_instances = if instances.is_empty() {
        None
    } else {
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("keel-mesh-instances"),
            contents: bytemuck::cast_slice(instances),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some((buf, instances.len() as u32))
    };

    GpuMesh {
        vertex_buf,
        index_buf,
        index_count: prim.mesh.indices.len() as u32,
        material_bg,
        static_instances,
    }
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: &TextureData,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("keel-pbr-tex"),
        size: wgpu::Extent3d {
            width: data.width.max(1),
            height: data.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(data.width.max(1) * 4),
            rows_per_image: Some(data.height.max(1)),
        },
        wgpu::Extent3d {
            width: data.width.max(1),
            height: data.height.max(1),
            depth_or_array_layers: 1,
        },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_hud_texture(
    device: &wgpu::Device,
    hud_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("keel-hud-rgba"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("keel-hud-bg"),
        layout: hud_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    });
    (tex, bg)
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("keel-depth"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let k = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_renderer_produces_non_blank_portrait_frame() {
        let mut session = KeelSession::new(SkinPack::default());
        session.autopedal_rpm_x10 = 900;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=20 {
            session.tick(i * 100);
        }
        let out = std::env::temp_dir().join("keel-render-pbr-smoke.png");
        match KeelRenderer::render_headless_png(&session, 270, 480, &out) {
            Ok(()) => {
                let meta = std::fs::metadata(&out).unwrap();
                assert!(meta.len() > 2_000, "PNG should contain real PBR geometry + Cairo HUD");
                let _ = std::fs::remove_file(&out);
            }
            Err(e) if e.contains("No wgpu adapter available") && std::env::var("CI").is_ok() => {
                // Headless CI runner without GPU or Vulkan software driver.
            }
            Err(e) => panic!("headless render failed: {e}"),
        }
    }

    #[test]
    fn slow_rider_does_not_win_prize_past_max_time_ms() {
        let mut skin = SkinPack::default();
        skin.prize_tiers.push(keel_core::PrizeTierConfig {
            id: "fast".into(),
            label_en: "FAST PRIZE".into(),
            label_ar: "جائزة".into(),
            max_time_ms: 1_000,
            stock: 3,
            has_cap: true,
            day_limit: 3,
        });
        let mut session = KeelSession::new(skin);
        session.engine.track_length_mm = 40_000;
        session.autopedal_rpm_x10 = 600;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=200 {
            if session.engine.state == RideState::Finish {
                break;
            }
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Finish);
        assert!(session.engine.elapsed_ms > 1_000);
        assert_eq!(session.engine.prize.stock, 3, "slow rider must not consume prize stock");
        assert_eq!(session.engine.prize.won_today, 0);
    }

    #[test]
    fn fast_rider_within_max_time_ms_wins_prize() {
        let mut skin = SkinPack::default();
        skin.prize_tiers.push(keel_core::PrizeTierConfig {
            id: "fast".into(),
            label_en: "FAST PRIZE".into(),
            label_ar: "جائزة".into(),
            max_time_ms: 10_000,
            stock: 3,
            has_cap: true,
            day_limit: 3,
        });
        let mut session = KeelSession::new(skin);
        session.engine.track_length_mm = 40_000;
        session.autopedal_rpm_x10 = 1_100;
        session.engine.start(true);
        session.engine.begin_ride();
        for i in 1..=200 {
            if session.engine.state == RideState::Finish {
                break;
            }
            session.tick(i * 100);
        }
        assert_eq!(session.engine.state, RideState::Finish);
        assert!(session.engine.elapsed_ms <= 10_000);
        assert_eq!(session.engine.prize.stock, 2);
        assert_eq!(session.engine.prize.won_today, 1);
    }
}
