// SPDX-License-Identifier: MIT

/// One textured triangle with independent horizontal smile and vertical mouth deltas.
pub fn expression_fixture() -> tempfile::NamedTempFile {
    let mut bin = Vec::new();
    for value in [
        0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    ] {
        bin.extend_from_slice(&value.to_le_bytes());
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    bin.extend_from_slice(png.get_ref());
    let json = serde_json::json!({
        "asset": {"version":"2.0"},
        "buffers": [{"byteLength":bin.len()}],
        "bufferViews": [
            {"buffer":0,"byteLength":36},
            {"buffer":0,"byteOffset":36,"byteLength":36},
            {"buffer":0,"byteOffset":72,"byteLength":36},
            {"buffer":0,"byteOffset":108,"byteLength":png.get_ref().len()}
        ],
        "accessors": [
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[0.25,0,0]},
            {"bufferView":2,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[0,0.5,0]}
        ],
        "images":[{"bufferView":3,"mimeType":"image/png"}],
        "textures":[{"source":0}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{
            "attributes":{"POSITION":0},"material":0,"targets":[{"POSITION":1},{"POSITION":2}]
        }]}],
        "extensionsUsed":["VRMC_vrm"],
        "extensions":{"VRMC_vrm":{"expressions":{"preset":{
            "happy":{"morphTargetBinds":[{"node":0,"index":0,"weight":1}]},
            "aa":{"morphTargetBinds":[{"node":0,"index":1,"weight":1}]}
        }}}}
    });
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&json).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    file
}
