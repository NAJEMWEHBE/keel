//! Checks a glTF model before the engine reads it. The glTF library trusts
//! sizes, types and links that its own validation lets through, and panics or
//! recurses without end when they are wrong. Each fault is refused by name.

use crate::scene::stays_in_folder;
use glam::Mat4;
use gltf::accessor::{DataType, Dimensions};
use gltf::{buffer, image, Accessor, Document, Semantic};
use std::path::Path;

/// Corners in one model. At 64 bytes each they fit the 256 MB buffer every
/// supported GPU offers.
const MAX_CORNERS: usize = 4_000_000;
const MAX_INDICES: usize = 64_000_000;
/// Nodes in one model, counting a shared node once for every place it stands.
const MAX_NODES: usize = 100_000;
/// Longest side of a picture, in pixels.
const MAX_PICTURE: u32 = 16_384;

pub(crate) struct Model {
    pub document: Document,
    pub buffers: Vec<buffer::Data>,
    pub images: Vec<image::Data>,
}

/// Reads a model, its data and its pictures. Everything outside the file must
/// be a plain file beside it.
pub(crate) fn open(path: &Path) -> Result<Model, String> {
    let failed = |e: gltf::Error| format!("gltf import failed: {e}");
    let bytes = std::fs::read(path).map_err(|e| format!("gltf import failed: {e}"))?;
    if bytes.starts_with(b"glTF") && bytes.get(8..12).is_none_or(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]]) < 12) {
        return Err("the file is shorter than its own header".into());
    }
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice_without_validation(&bytes).map_err(failed)?;
    let json = document.into_json();
    let known = json.accessors.len();
    let positions = gltf::json::validation::Checked::Valid(Semantic::Positions);
    for primitive in json.meshes.iter().flat_map(|mesh| &mesh.primitives) {
        if primitive.attributes.get(&positions).is_some_and(|at| at.value() >= known) {
            return Err("POSITION points at data that is not there".into());
        }
    }
    let document = Document::from_json(json).map_err(failed)?;
    for (i, picture) in document.as_json().images.iter().enumerate() {
        if picture.uri.is_none() && (picture.buffer_view.is_none() || picture.mime_type.is_none()) {
            return Err(format!("image {i} does not say where or what it is"));
        }
    }
    let json = document.as_json();
    let uris = json.buffers.iter().map(|b| &b.uri).chain(json.images.iter().map(|i| &i.uri));
    for uri in uris.flatten().filter(|uri| !uri.starts_with("data:")) {
        // Judge the name the library will open, not its spelling.
        let name = urlencoding::decode(uri).map_err(|_| format!("the model asks for \"{uri}\", which is not a file name"))?;
        if uri.contains(':') || !stays_in_folder(&name) {
            return Err(format!("the model asks for \"{uri}\", which is outside its folder"));
        }
    }

    let buffers = gltf::import_buffers(&document, path.parent(), blob).map_err(failed)?;
    for picture in document.images() {
        if let image::Source::View { view, .. } = picture.source()
            && view_bytes(&view, &buffers).is_none()
        {
            return Err(format!("image {} lies past the end of its data", picture.index()));
        }
    }
    let images = gltf::import_images(&document, path.parent(), &buffers).map_err(failed)?;
    for (i, picture) in images.iter().enumerate() {
        if picture.width.max(picture.height) > MAX_PICTURE {
            return Err(format!(
                "image {i} is {} x {} pixels, and the longest side may be {MAX_PICTURE}",
                picture.width, picture.height
            ));
        }
    }
    Ok(Model { document, buffers, images })
}

fn view_bytes<'a>(view: &buffer::View, buffers: &'a [buffer::Data]) -> Option<&'a [u8]> {
    let end = view.offset().checked_add(view.length())?;
    buffers.get(view.buffer().index())?.get(view.offset()..end)
}

/// Whether `count` values of `size` bytes lie inside the view.
fn check_values(
    what: &str,
    view: &buffer::View,
    offset: usize,
    count: usize,
    size: usize,
    buffers: &[buffer::Data],
) -> Result<(), String> {
    let stride = view.stride().unwrap_or(size);
    if stride < size {
        return Err(format!("{what} has a stride of {stride} bytes, but each value takes {size}"));
    }
    let end = (count - 1).checked_mul(stride).and_then(|n| n.checked_add(size)).and_then(|n| n.checked_add(offset));
    match (end, view_bytes(view, buffers)) {
        (Some(end), Some(bytes)) if end <= bytes.len() => Ok(()),
        _ => Err(format!("{what} reads past the end of its data")),
    }
}

fn check_accessor(
    what: &str,
    accessor: &Accessor,
    shapes: &[Dimensions],
    types: &[DataType],
    most: usize,
    buffers: &[buffer::Data],
) -> Result<(), String> {
    let (shape, kind, count) = (accessor.dimensions(), accessor.data_type(), accessor.count());
    if !shapes.contains(&shape) || !types.contains(&kind) {
        return Err(format!("{what} holds {shape:?} of {kind:?}, which it cannot be"));
    }
    if count == 0 {
        return Err(format!("{what} is empty"));
    }
    if count > most {
        return Err(format!("{what} has {count} values, and a model may have {most}"));
    }
    if accessor.view().is_none() && accessor.sparse().is_none() {
        return Err(format!("{what} has no data"));
    }
    if let Some(view) = accessor.view() {
        check_values(what, &view, accessor.offset(), count, accessor.size(), buffers)?;
    }
    if let Some(sparse) = accessor.sparse() {
        let (changed, places, values) = (sparse.count(), sparse.indices(), sparse.values());
        if changed == 0 || changed > count {
            return Err(format!("{what} changes {changed} of its {count} values"));
        }
        check_values(what, &places.view(), places.offset(), changed, places.index_type().size(), buffers)?;
        check_values(what, &values.view(), values.offset(), changed, accessor.size(), buffers)?;
    }
    Ok(())
}

/// Running size of one model across every place its meshes stand.
#[derive(Default)]
pub(crate) struct Size {
    corners: usize,
    indices: usize,
}

/// Checks everything the engine reads from a primitive.
pub(crate) fn check_primitive(
    primitive: &gltf::Primitive,
    buffers: &[buffer::Data],
    size: &mut Size,
) -> Result<(), String> {
    use DataType::{F32, U16, U32, U8};
    use Dimensions::{Scalar, Vec2, Vec3, Vec4};
    let Some(positions) = primitive.get(&Semantic::Positions) else {
        return Err("a mesh has no POSITION".into());
    };
    check_accessor("POSITION", &positions, &[Vec3], &[F32], MAX_CORNERS, buffers)?;
    let corners = positions.count();
    for (semantic, name, shapes, types) in [
        (Semantic::Normals, "NORMAL", &[Vec3][..], &[F32][..]),
        (Semantic::Tangents, "TANGENT", &[Vec4], &[F32]),
        (Semantic::TexCoords(0), "TEXCOORD_0", &[Vec2], &[U8, U16, F32]),
        (Semantic::Colors(0), "COLOR_0", &[Vec3, Vec4], &[U8, U16, F32]),
    ] {
        let Some(accessor) = primitive.get(&semantic) else { continue };
        check_accessor(name, &accessor, shapes, types, MAX_CORNERS, buffers)?;
        if accessor.count() != corners {
            return Err(format!("{name} has {} values for {corners} corners", accessor.count()));
        }
    }
    let indices = match primitive.indices() {
        Some(indices) => {
            check_accessor("the list of indices", &indices, &[Scalar], &[U8, U16, U32], MAX_INDICES, buffers)?;
            indices.count()
        }
        None => corners,
    };
    if !indices.is_multiple_of(3) {
        return Err(format!("{indices} corners do not make whole triangles"));
    }
    size.corners += corners;
    size.indices += indices;
    if size.corners > MAX_CORNERS || size.indices > MAX_INDICES {
        return Err(format!("the model has more than {MAX_CORNERS} corners or {MAX_INDICES} indices"));
    }
    Ok(())
}

/// Every mesh of the scene and where it stands, in file order.
pub(crate) fn placed_meshes(document: &Document) -> Result<Vec<(usize, Mat4)>, String> {
    let mut placed = Vec::new();
    let Some(scene) = document.default_scene().or_else(|| document.scenes().next()) else {
        return Ok(placed);
    };
    // A path longer than the number of nodes must pass one of them twice.
    let deepest = document.nodes().len();
    let mut seen = 0;
    let mut waiting: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY, 1)).collect();
    waiting.reverse();
    while let Some((node, parent, depth)) = waiting.pop() {
        if depth > deepest {
            return Err(format!("node {} stands inside itself", node.index()));
        }
        seen += 1;
        if seen > MAX_NODES {
            return Err(format!("the model places more than {MAX_NODES} nodes"));
        }
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        if let Some(mesh) = node.mesh() {
            placed.push((mesh.index(), world));
        }
        let first = waiting.len();
        waiting.extend(node.children().map(|child| (child, world, depth + 1)));
        waiting[first..].reverse();
    }
    Ok(placed)
}
