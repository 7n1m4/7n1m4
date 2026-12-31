// SPDX-License-Identifier: MIT

/// Capture a settled fixture subtree and the full runtime tree without advancing the UI.
pub(super) fn save(ui: &mut rune::Runtime<anima_app::State>, env: &str, root: &str, name: &str) {
    let Some(directory) = std::env::var_os(env) else {
        return;
    };
    let directory = std::path::Path::new(&directory);
    std::fs::create_dir_all(directory).unwrap();
    let tree = rune::tooling::tree_json_core(ui.core(), 0.);
    let pixels = ui.capture_subtree_pixels(root).unwrap();
    pixels
        .with_rgba(|width, height, bytes| {
            image::save_buffer(
                directory.join(format!("{name}.png")),
                bytes,
                width,
                height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        })
        .expect("fixture capture must be CPU readable");
    std::fs::write(directory.join(format!("{name}.json")), tree.to_string()).unwrap();
}
