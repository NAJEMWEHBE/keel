//! Material textures: complete mip chains, and the tiling surface grain that
//! keeps large natural surfaces crisp when the camera is close to them.

use glam::{Vec2, Vec3};
use keel_core::{PbrPrimitiveMesh, TextureData};

pub(crate) const GRAIN_SIZE: usize = 512;
/// World size of one grain tile.
const GRAIN_METRES: f32 = 1.8;

/// Levels in a complete mip chain, down to a single texel.
pub(crate) fn mip_levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).max(1).leading_zeros()
}

/// Halves an RGBA picture until neither side is longer than `most`.
fn shrink_to(most: u32, [mut width, mut height]: [u32; 2], rgba: &[u8]) -> ([u32; 2], Vec<u8>) {
    let mut texels = rgba.to_vec();
    while width.max(height) > most.max(1) {
        let (w, h) = ((width / 2).max(1), (height / 2).max(1));
        let at = |x: u32, y: u32, c: usize| {
            let (x, y) = (x.min(width - 1) as usize, y.min(height - 1) as usize);
            texels[(y * width as usize + x) * 4 + c] as u32
        };
        let mut half = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                half.extend((0..4).map(|c| {
                    let sum = at(x * 2, y * 2, c) + at(x * 2 + 1, y * 2, c)
                        + at(x * 2, y * 2 + 1, c) + at(x * 2 + 1, y * 2 + 1, c);
                    ((sum + 2) / 4) as u8
                }));
            }
        }
        (width, height, texels) = (w, h, half);
    }
    ([width, height], texels)
}

/// Grain tiles per UV unit for a rough, non-metal, textured surface, before
/// the scale a scene places it at. `0.0` leaves the surface alone.
pub(crate) fn grain_tiles(prim: &PbrPrimitiveMesh) -> f32 {
    let m = &prim.material;
    if m.base_color_tex.is_none() || m.metallic_factor > 0.1 || m.roughness_factor < 0.6 {
        return 0.0;
    }
    // Compare surface area with atlas area, so a tile keeps its real size
    // however tightly the model was unwrapped.
    let (mut world, mut atlas) = (0.0f64, 0.0f64);
    for tri in prim.mesh.indices.as_chunks::<3>().0 {
        let [Some(a), Some(b), Some(c)] = tri.map(|i| prim.mesh.vertices.get(i as usize)) else {
            return 0.0;
        };
        let edge = |v: &keel_core::Vertex| Vec3::from_array(v.position) - Vec3::from_array(a.position);
        let edge_uv = |v: &keel_core::Vertex| Vec2::from_array(v.uv) - Vec2::from_array(a.uv);
        world += edge(b).cross(edge(c)).length() as f64;
        atlas += edge_uv(b).perp_dot(edge_uv(c)).abs() as f64;
    }
    let tiles = (world / atlas).sqrt() as f32 / GRAIN_METRES;
    if atlas > 1e-6 && tiles.is_finite() { tiles } else { 0.0 }
}

/// Tiling stone grain, one byte per texel, centred on mid grey.
pub(crate) fn grain() -> Vec<u8> {
    let lattice = |x: usize, y: usize, seed: u32| {
        let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed;
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        (h ^ (h >> 15)) as f32 / u32::MAX as f32
    };
    // Every octave wraps at the tile edge.
    let octave = |x: usize, y: usize, cells: usize, seed: u32| {
        let step = GRAIN_SIZE / cells;
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (cx, cy) = (x / step, y / step);
        let fx = ease((x % step) as f32 / step as f32);
        let fy = ease((y % step) as f32 / step as f32);
        let at = |dx: usize, dy: usize| lattice((cx + dx) % cells, (cy + dy) % cells, seed);
        let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
        let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
        top + (bottom - top) * fy
    };
    let mut raw = Vec::with_capacity(GRAIN_SIZE * GRAIN_SIZE);
    for y in 0..GRAIN_SIZE {
        for x in 0..GRAIN_SIZE {
            let pits = (octave(x, y, 16, 11) * 2.0 - 1.0).abs().min((octave(x, y, 32, 23) * 2.0 - 1.0).abs());
            raw.push(0.30 * octave(x, y, 8, 3) + 0.75 * pits.sqrt()
                + 0.34 * octave(x, y, 64, 37) + 0.26 * octave(x, y, 128, 41) + 0.16 * octave(x, y, 256, 53));
        }
    }
    let count = raw.len() as f32;
    let mean = raw.iter().sum::<f32>() / count;
    let spread = (raw.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / count).sqrt();
    raw.iter().map(|v| (127.5 + (v - mean) / spread * 42.0).clamp(0.0, 255.0) as u8).collect()
}

const DOWNSAMPLE: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}
// Averages the exact source area under each target texel. An odd size does not
// halve evenly, so up to three texels a side share the average by coverage.
@fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(source));
    let step = vec2<f32>(size) / vec2<f32>(max(size / 2, vec2<i32>(1)));
    let lo = floor(at.xy) * step;
    let hi = lo + step;
    let first = vec2<i32>(floor(lo + vec2<f32>(0.001)));
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let cell = first + vec2<i32>(x, y);
            let cover = max(min(hi, vec2<f32>(cell) + 1.0) - max(lo, vec2<f32>(cell)), vec2<f32>(0.0));
            sum += textureLoad(source, min(cell, size - 1), 0) * cover.x * cover.y;
        }
    }
    return sum / (step.x * step.y);
}";

/// Uploads material textures and fills their mip chains on the GPU. The
/// filtering runs through sRGB views, so colours average as light.
pub(crate) struct TextureLoader {
    layout: wgpu::BindGroupLayout,
    pipelines: [(wgpu::TextureFormat, wgpu::RenderPipeline); 3],
}

impl TextureLoader {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("keel-downsample"),
            source: wgpu::ShaderSource::Wgsl(DOWNSAMPLE.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("keel-downsample-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("keel-downsample-layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipelines = [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::R8Unorm,
        ]
        .map(|format| {
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("keel-downsample-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    targets: &[Some(format.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            (format, pipeline)
        });
        Self { layout, pipelines }
    }

    pub(crate) fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &TextureData,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        // An image without all its pixels becomes plain white.
        let needed = data.width as usize * data.height as usize * 4;
        if needed == 0 || data.rgba.len() < needed {
            return self.upload_texels(device, queue, [1, 1], &[255; 4], format);
        }
        let most = device.limits().max_texture_dimension_2d;
        if data.width.max(data.height) > most {
            let (size, texels) = shrink_to(most, [data.width, data.height], &data.rgba);
            eprintln!("a {} x {} picture is too large for this GPU, so it is drawn at {} x {}",
                data.width, data.height, size[0], size[1]);
            return self.upload_texels(device, queue, size, &texels, format);
        }
        self.upload_texels(device, queue, [data.width, data.height], &data.rgba, format)
    }

    pub(crate) fn upload_grain(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Texture {
        self.upload_texels(device, queue, [GRAIN_SIZE as u32; 2], &grain(), wgpu::TextureFormat::R8Unorm)
    }

    fn upload_texels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        [width, height]: [u32; 2],
        texels: &[u8],
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let levels = mip_levels(width, height);
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        if cfg!(test) {
            usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("keel-material-texture"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: format.block_copy_size(None).map(|bytes| bytes * width),
                rows_per_image: Some(height),
            },
            size,
        );
        if levels > 1
            && let Some((_, pipeline)) = self.pipelines.iter().find(|(f, _)| *f == format)
        {
            let level = |base_mip_level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            let mut encoder = device.create_command_encoder(&Default::default());
            for target in 1..levels {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&level(target - 1)),
                    }],
                });
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("keel-downsample-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &level(target),
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..3, 0..1);
            }
            // One submission per texture lets the driver free the upload copy
            // before the next one, instead of holding every texture twice.
            queue.submit([encoder.finish()]);
        }
        texture
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keel_core::{MeshData, PbrMaterialData, Vertex};

    fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        // WGPU_BACKEND=gl runs these on OpenGL, the fallback on older kiosks.
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()));
        let Some(adapter) = adapter else {
            assert!(std::env::var("CI").is_ok(), "No wgpu adapter available");
            return None;
        };
        println!("texture tests on {:?}", adapter.get_info().backend);
        Some(pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).unwrap())
    }

    /// Reads one texel of a mip level.
    fn texel(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, level: u32) -> [u8; 4] {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { mip_level: level, ..texture.as_image_copy() },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None },
            },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::Maintain::Wait);
        let bytes = buffer.slice(..).get_mapped_range();
        [bytes[0], bytes[1], bytes[2], bytes[3]]
    }

    fn checkerboard(size: u32) -> TextureData {
        let mut rgba = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        TextureData { width: size, height: size, rgba }
    }

    #[test]
    fn mip_chain_reaches_one_texel() {
        assert_eq!(mip_levels(2048, 2048), 12);
        assert_eq!(mip_levels(300, 5), 9);
        assert_eq!(mip_levels(1, 1), 1);
        assert_eq!(mip_levels(0, 0), 1);
    }

    #[test]
    fn smaller_mips_average_colour_as_light_and_data_as_numbers() {
        let Some((device, queue)) = gpu() else { return };
        let loader = TextureLoader::new(&device);
        // Half white, half black is 188 as sRGB light and 128 as plain data.
        for (format, expected) in [
            (wgpu::TextureFormat::Rgba8UnormSrgb, 188i32),
            (wgpu::TextureFormat::Rgba8Unorm, 128),
        ] {
            let texture = loader.upload(&device, &queue, &checkerboard(64), format);
            assert_eq!(texture.mip_level_count(), 7);
            for level in [1, 6] {
                let [r, g, b, a] = texel(&device, &queue, &texture, level);
                for v in [r, g, b] {
                    assert!((v as i32 - expected).abs() <= 2, "{format:?} level {level}: {v}");
                }
                assert_eq!(a, 255);
            }
        }
    }

    #[test]
    fn odd_sizes_keep_every_texel_in_the_average() {
        let Some((device, queue)) = gpu() else { return };
        let loader = TextureLoader::new(&device);
        let image = |width: u32, height: u32, texels: &[u8]| TextureData {
            width,
            height,
            rgba: texels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        };
        // Plain data, so the expected value is the ordinary mean.
        for (width, height, texels, expected) in [
            (3, 1, vec![255, 0, 255], 170i32),
            (1, 3, vec![255, 0, 255], 170),
            (3, 3, vec![255, 255, 255, 255, 0, 255, 255, 255, 255], 227),
            (5, 1, vec![0, 0, 0, 0, 255], 51),
            (7, 1, vec![255, 0, 0, 0, 0, 0, 0], 36),
        ] {
            let data = image(width, height, &texels);
            let texture = loader.upload(&device, &queue, &data, wgpu::TextureFormat::Rgba8Unorm);
            let last = texture.mip_level_count() - 1;
            let [v, ..] = texel(&device, &queue, &texture, last);
            assert!((v as i32 - expected).abs() <= 2, "{width}x{height}: {v}, wanted {expected}");
        }
    }

    #[test]
    fn short_or_empty_images_upload_as_plain_white() {
        let Some((device, queue)) = gpu() else { return };
        let loader = TextureLoader::new(&device);
        for (width, height, rgba) in [(0, 0, vec![]), (4, 4, vec![9; 8])] {
            let data = TextureData { width, height, rgba };
            let texture = loader.upload(&device, &queue, &data, wgpu::TextureFormat::Rgba8Unorm);
            assert_eq!(texel(&device, &queue, &texture, 0), [255; 4], "{width}x{height}");
        }
    }

    #[test]
    fn grain_skips_malformed_geometry() {
        let mut broken = slab(18.0, 1.0, 0.0, 0.8);
        broken.mesh.indices = vec![0, 1, 999];
        assert_eq!(grain_tiles(&broken), 0.0);
        let mut nan = slab(18.0, 1.0, 0.0, 0.8);
        nan.mesh.vertices[0].uv = [f32::NAN; 2];
        assert_eq!(grain_tiles(&nan), 0.0);
    }

    fn slab(metres: f32, uv: f32, metallic: f32, roughness: f32) -> PbrPrimitiveMesh {
        let corner = |x: f32, z: f32| Vertex {
            position: [x * metres, 0.0, z * metres],
            normal: [0.0, 1.0, 0.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
            uv: [x * uv, z * uv],
            color: [1.0; 3],
            emissive: 0.0,
        };
        PbrPrimitiveMesh {
            mesh: MeshData {
                vertices: vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)],
                indices: vec![0, 2, 1, 0, 3, 2],
            },
            material: PbrMaterialData {
                metallic_factor: metallic,
                roughness_factor: roughness,
                base_color_tex: Some(TextureData::solid([255; 4])),
                ..Default::default()
            },
        }
    }

    #[test]
    fn grain_keeps_its_real_size_and_skips_metal() {
        assert!((grain_tiles(&slab(18.0, 1.0, 0.0, 0.8)) - 10.0).abs() < 0.01);
        // The same slab packed into a quarter of the atlas needs four times the tiles.
        assert!((grain_tiles(&slab(18.0, 0.25, 0.0, 0.8)) - 40.0).abs() < 0.01);
        assert_eq!(grain_tiles(&slab(18.0, 1.0, 0.7, 0.8)), 0.0);
        assert_eq!(grain_tiles(&slab(18.0, 1.0, 0.0, 0.3)), 0.0);
        assert_eq!(grain_tiles(&slab(18.0, 0.0, 0.0, 0.8)), 0.0, "no UVs");
        let mut plain = slab(18.0, 1.0, 0.0, 0.8);
        plain.material.base_color_tex = None;
        assert_eq!(grain_tiles(&plain), 0.0);
    }

    #[test]
    fn grain_tiles_without_a_seam_or_a_brightness_shift() {
        let g = grain();
        let n = GRAIN_SIZE;
        let at = |x: usize, y: usize| g[y * n + x] as f32;
        let mean = g.iter().map(|&v| v as f32).sum::<f32>() / g.len() as f32;
        assert!((mean - 127.5).abs() < 2.0, "mean {mean}");
        let spread = (g.iter().map(|&v| (v as f32 - mean).powi(2)).sum::<f32>() / g.len() as f32).sqrt();
        assert!(spread > 25.0, "spread {spread}");
        let step = |a: usize, b: usize| (0..n).map(|y| (at(a, y) - at(b, y)).abs()).sum::<f32>() / n as f32;
        let inside = (0..n - 1).map(|x| step(x, x + 1)).fold(0.0, f32::max);
        assert!(step(n - 1, 0) <= inside * 1.05, "vertical seam");
        let row = |a: usize, b: usize| (0..n).map(|x| (at(x, a) - at(x, b)).abs()).sum::<f32>() / n as f32;
        let inside = (0..n - 1).map(|y| row(y, y + 1)).fold(0.0, f32::max);
        assert!(row(n - 1, 0) <= inside * 1.05, "horizontal seam");
    }
}
