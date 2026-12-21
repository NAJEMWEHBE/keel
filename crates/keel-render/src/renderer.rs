use crate::hud::{HudBuilder, HudVertex};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use keel_core::{
    CadenceTracker, Language, MeshData, RideEngine, RideState, SensorState, SkinPack, Vertex,
    WorldScene,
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
    light_dir_and_density: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
}

struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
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
    pub countdown_ms: u64,
    pub finish_hold_ms: u64,
    pub attract_t: f32,
    pub prop_angle_rad: f32,
    pub current_rpm_x10: u64,
}

impl KeelSession {
    pub fn new(skin: SkinPack) -> Self {
        let language = skin.default_language;
        let world = WorldScene::build_deep_sea(&skin);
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
            countdown_ms: 0,
            finish_hold_ms: 0,
            attract_t: 0.05,
            prop_angle_rad: 0.0,
            current_rpm_x10: 0,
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

        let ble_rpm = self.cadence.current_rpm_x10(now_ms);
        let rpm_x10 = ble_rpm.max(self.autopedal_rpm_x10).max(self.simulated_rpm_x10);
        self.current_rpm_x10 = rpm_x10;
        // Decay keyboard pedal tap smoothly
        self.simulated_rpm_x10 = self.simulated_rpm_x10.saturating_sub(dt_ms / 2);

        let dt_s = dt_ms as f32 * 0.001;
        let spin_rate = 2.2 + (rpm_x10 as f32 / 100.0) * 1.8 + if self.engine.boost_active_ms > 0 { 10.0 } else { 0.0 };
        self.prop_angle_rad = (self.prop_angle_rad + spin_rate * dt_s) % std::f32::consts::TAU;

        match self.engine.state {
            RideState::Attract => {
                self.attract_t = (self.attract_t + dt_s * 0.018) % 0.92;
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
    pipeline_hud: wgpu::RenderPipeline,
    camera_buf: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    dynamic_instance_buf: wgpu::Buffer,
    hud_vertex_buf: wgpu::Buffer,
    hud_capacity: usize,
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
            label: Some("keel3d"),
            source: wgpu::ShaderSource::Wgsl(include_str!("keel3d.wgsl").into()),
        });
        let shader_hud = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud2d"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hud2d.wgsl").into()),
        });

        let camera_uniform = CameraUniform {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 0.0, 1.0],
            fog_color: [0.02, 0.16, 0.28, 1.0],
            light_dir_and_density: [0.25, 0.95, 0.18, 0.012],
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

        let pipeline_layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-3d-layout"),
            bind_group_layouts: &[&camera_bgl],
            push_constant_ranges: &[],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 36,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };

        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<InstanceRaw>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline_3d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-3d-pipeline"),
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

        let pipeline_layout_hud = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-hud-layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });

        let pipeline_hud = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("keel-hud-pipeline"),
            layout: Some(&pipeline_layout_hud),
            vertex: wgpu::VertexState {
                module: &shader_hud,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x2,
                        },
                        wgpu::VertexAttribute {
                            offset: 8,
                            shader_location: 1,
                            format: wgpu::VertexFormat::Float32x4,
                        },
                    ],
                }],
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
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let meshes = upload_world_meshes(&device, world);

        let dynamic_instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-dyn-instances"),
            size: (std::mem::size_of::<InstanceRaw>() * 8) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let hud_capacity = 24_000usize;
        let hud_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("keel-hud-vbo"),
            size: (std::mem::size_of::<HudVertex>() * hud_capacity) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let depth_view = create_depth_view(&device, width, height);

        Self {
            device,
            queue,
            pipeline_3d,
            pipeline_hud,
            camera_buf,
            camera_bind_group,
            dynamic_instance_buf,
            hud_vertex_buf,
            hud_capacity,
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
        }
    }

    pub fn render_to_view(&mut self, target_view: &wgpu::TextureView, session: &KeelSession) {
        let progress = session.active_progress();
        let frame = session.world.track.sample_frame(progress);

        let boost_active = session.engine.boost_active_ms > 0;
        let fov_deg = if boost_active { 72.0f32 } else { 60.0f32 };
        let aspect = self.width as f32 / self.height as f32;

        // Third-person chase camera behind & slightly above the sculpted submarine
        let cam_pos = frame.position - frame.forward * 9.5 + frame.up * 3.1;
        let cam_target = frame.position + frame.forward * 14.0 + frame.up * 0.4;
        let view = Mat4::look_at_rh(cam_pos, cam_target, Vec3::Y);
        let proj = Mat4::perspective_rh(fov_deg.to_radians(), aspect, 0.25, 280.0);
        let view_proj = proj * view;

        let fog = lerp_rgb(
            session.skin.surface_water_color,
            session.skin.abyss_water_color,
            progress,
        );
        let fog_density = 0.0085 + progress * 0.0075;

        let ubo = CameraUniform {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [cam_pos.x, cam_pos.y, cam_pos.z, 1.0],
            fog_color: [fog[0], fog[1], fog[2], 1.0],
            light_dir_and_density: [0.22, 0.96, 0.16, fog_density],
        };
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&ubo));

        // Hero submarine + spinning rear propeller + turbo boost plume
        let sub_model = frame.model_matrix(Vec3::ONE);
        let prop_local = Mat4::from_translation(Vec3::new(0.0, 0.0, -2.35))
            * Mat4::from_rotation_z(session.prop_angle_rad);
        let prop_model = sub_model * prop_local;
        let plume_scale = if boost_active {
            Vec3::new(1.25, 1.25, 1.75)
        } else if session.current_rpm_x10 > 200 {
            Vec3::new(0.55, 0.55, 0.65)
        } else {
            Vec3::ZERO
        };
        let plume_model = sub_model * Mat4::from_scale(plume_scale);

        let dyn_instances = [
            InstanceRaw {
                model: sub_model.to_cols_array_2d(),
            },
            InstanceRaw {
                model: prop_model.to_cols_array_2d(),
            },
            InstanceRaw {
                model: plume_model.to_cols_array_2d(),
            },
        ];
        self.queue
            .write_buffer(&self.dynamic_instance_buf, 0, bytemuck::cast_slice(&dyn_instances));

        // Build crisp HUD overlay
        let hud_verts = build_hud_overlay(session, self.width, self.height);
        let hud_count = hud_verts.len().min(self.hud_capacity);
        if hud_count > 0 {
            self.queue.write_buffer(
                &self.hud_vertex_buf,
                0,
                bytemuck::cast_slice(&hud_verts[..hud_count]),
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("keel-frame-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-3d-pass"),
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

            // Draw all instanced world props (under 10 draw calls total!)
            for mesh in &self.meshes {
                if let Some((inst_buf, inst_count)) = &mesh.static_instances
                    && *inst_count > 0
                    && mesh.index_count > 0
                {
                    pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
                    pass.set_vertex_buffer(1, inst_buf.slice(..));
                    pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..*inst_count);
                }
            }

            // Draw dynamic hero submarine, propeller, and thruster plume
            let inst_stride = std::mem::size_of::<InstanceRaw>() as u64;
            for (slot, mesh_id) in [
                (0u64, session.world.sub_mesh_id),
                (1u64, session.world.prop_mesh_id),
                (2u64, session.world.plume_mesh_id),
            ] {
                if let Some(mesh) = self.meshes.get(mesh_id)
                    && mesh.index_count > 0
                {
                    pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
                    pass.set_vertex_buffer(
                        1,
                        self.dynamic_instance_buf
                            .slice((slot * inst_stride)..((slot + 1) * inst_stride)),
                    );
                    pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
        }

        if hud_count > 0 {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("keel-hud-pass"),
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
            pass.set_vertex_buffer(0, self.hud_vertex_buf.slice(..));
            pass.draw(0..hud_count as u32, 0..1);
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
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.render_to_view(&view, session);

        let bytes_per_pixel = 4u32;
        let unpadded_row = width * bytes_per_pixel;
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
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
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

fn build_hud_overlay(session: &KeelSession, width: u32, height: u32) -> Vec<HudVertex> {
    let mut hud = HudBuilder::new(width, height);
    let scale = (width as f32 / 180.0).clamp(2.2, 12.0);
    let accent = [
        session.skin.accent_color[0],
        session.skin.accent_color[1],
        session.skin.accent_color[2],
        0.95,
    ];
    let glow = [
        session.skin.glow_color[0],
        session.skin.glow_color[1],
        session.skin.glow_color[2],
        1.0,
    ];
    let panel = [0.02, 0.07, 0.14, 0.72];
    let white = [0.96, 0.99, 1.0, 1.0];

    // Top banner (Brand + Zone + Language badge)
    hud.rect_norm(0.04, 0.025, 0.92, 0.085, panel);
    hud.rect_norm(0.04, 0.025, 0.92, 0.005, accent);
    let zone_idx = session.engine.zone_index(session.skin.zones.len().max(1));
    let zone_en = session.skin.zone_label(zone_idx, Language::En);
    hud.text_norm(&session.skin.brand_en, 0.07, 0.042, scale * 0.9, accent);
    hud.text_norm(zone_en, 0.07, 0.076, scale * 1.05, white);
    let (lang_tag, lang_x) = match session.language {
        Language::En => ("EN", 0.84),
        Language::Ar => ("AR-RTL", 0.72),
    };
    hud.text_norm(lang_tag, lang_x, 0.044, scale * 0.85, glow);

    // Depth progress bar right under top banner
    let prog = session.active_progress();
    hud.rect_norm(0.04, 0.12, 0.92, 0.016, [0.05, 0.14, 0.24, 0.82]);
    hud.rect_norm(0.04, 0.12, 0.92 * prog, 0.016, glow);

    // State-specific center banner
    match session.engine.state {
        RideState::Attract => {
            hud.rect_norm(0.08, 0.36, 0.84, 0.20, [0.01, 0.06, 0.13, 0.78]);
            hud.rect_norm(0.08, 0.36, 0.84, 0.006, glow);
            hud.text_norm(&session.skin.title_en, 0.14, 0.40, scale * 1.65, white);
            hud.text_norm(&session.skin.subtitle_en, 0.14, 0.48, scale * 1.15, glow);
        }
        RideState::WakeWait => {
            hud.rect_norm(0.08, 0.40, 0.84, 0.14, [0.08, 0.06, 0.02, 0.82]);
            hud.text_norm("PEDAL TO WAKE SENSOR", 0.14, 0.45, scale * 1.1, [1.0, 0.86, 0.24, 1.0]);
        }
        RideState::Countdown => {
            let secs = (session.countdown_ms / 800) + 1;
            hud.rect_norm(0.32, 0.38, 0.36, 0.16, panel);
            hud.text_norm(&format!("DIVE {secs}"), 0.38, 0.43, scale * 1.8, glow);
        }
        RideState::Finish => {
            hud.rect_norm(0.08, 0.30, 0.84, 0.32, [0.01, 0.08, 0.16, 0.86]);
            hud.rect_norm(0.08, 0.30, 0.84, 0.008, [1.0, 0.82, 0.22, 1.0]);
            hud.text_norm("VAULT REACHED!", 0.16, 0.34, scale * 1.5, [1.0, 0.86, 0.26, 1.0]);
            let sec = session.engine.elapsed_ms as f32 * 0.001;
            let rank = session.engine.last_finish_rank.unwrap_or(1);
            hud.text_norm(&format!("TIME {sec:.2}S"), 0.16, 0.43, scale * 1.35, white);
            hud.text_norm(&format!("RANK #{rank}"), 0.16, 0.51, scale * 1.25, glow);
        }
        RideState::Ride => {}
    }

    // Bottom telemetry dock (Speed, Turbo Boost Gauge, Sensor Status)
    hud.rect_norm(0.04, 0.84, 0.92, 0.13, panel);
    hud.rect_norm(0.04, 0.84, 0.92, 0.005, accent);
    let kmh = session.engine.speed_kmh().round() as u32;
    let depth_m = (prog * 1200.0).round() as u32;
    hud.text_norm(&format!("{kmh:02} KMH"), 0.08, 0.865, scale * 1.35, white);
    hud.text_norm(&format!("DEPTH {depth_m:04}M"), 0.50, 0.865, scale * 1.15, accent);

    // Boost charge bar
    let charge_frac = (session.engine.boost_charge as f32 / 1000.0).clamp(0.0, 1.0);
    let boost_col = if session.engine.boost_active_ms > 0 {
        [1.0, 0.82, 0.20, 1.0]
    } else if charge_frac >= 1.0 {
        glow
    } else {
        accent
    };
    hud.rect_norm(0.08, 0.915, 0.84, 0.018, [0.05, 0.12, 0.20, 0.9]);
    hud.rect_norm(0.08, 0.915, 0.84 * charge_frac, 0.018, boost_col);

    let sensor_label = match session.sensor_state {
        SensorState::Connected => format!("BLE {}", session.sensor_name),
        SensorState::Searching => "BLE SEARCHING".to_string(),
        SensorState::Connecting => "BLE CONNECTING".to_string(),
        SensorState::Sleeping => "BLE SLEEPING".to_string(),
        SensorState::Off => "BLE OFF".to_string(),
    };
    hud.text_norm(&sensor_label, 0.08, 0.945, scale * 0.72, [0.72, 0.86, 0.94, 0.9]);

    if session.staff_menu_open {
        hud.rect_norm(0.10, 0.20, 0.80, 0.22, [0.06, 0.02, 0.10, 0.92]);
        hud.text_norm("STAFF MENU", 0.16, 0.23, scale * 1.3, [1.0, 0.82, 0.22, 1.0]);
        hud.text_norm(
            &format!("RIDES: {}", session.engine.completed_rides),
            0.16,
            0.29,
            scale * 0.95,
            white,
        );
        hud.text_norm(
            &format!("PRIZE LEFT: {}", session.engine.prize.left_for_slot(session.engine.stocked)),
            0.16,
            0.34,
            scale * 0.95,
            glow,
        );
    }

    hud.vertices
}

fn upload_world_meshes(device: &wgpu::Device, world: &WorldScene) -> Vec<GpuMesh> {
    world
        .meshes
        .iter()
        .enumerate()
        .map(|(mesh_id, mesh)| {
            let instances: Vec<InstanceRaw> = world
                .static_instances
                .iter()
                .filter(|inst| inst.mesh_id == mesh_id)
                .map(|inst| InstanceRaw {
                    model: inst.model.to_cols_array_2d(),
                })
                .collect();
            upload_single_mesh(device, mesh, &instances)
        })
        .collect()
}

fn upload_single_mesh(device: &wgpu::Device, mesh: &MeshData, instances: &[InstanceRaw]) -> GpuMesh {
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-vbo"),
        contents: bytemuck::cast_slice(&mesh.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("keel-mesh-ibo"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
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
        index_count: mesh.indices.len() as u32,
        static_instances,
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("keel-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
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
        let out = std::env::temp_dir().join("keel-render-smoke-test.png");
        KeelRenderer::render_headless_png(&session, 270, 480, &out).unwrap();
        let meta = std::fs::metadata(&out).unwrap();
        assert!(meta.len() > 2_000, "PNG should contain real 3D geometry + HUD");
        let _ = std::fs::remove_file(&out);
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
