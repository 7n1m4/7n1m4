// SPDX-License-Identifier: MIT

#![cfg(target_os = "android")]
#![forbid(unsafe_code)]

fn start() {
    anima_app::start();
}

rune::android_main!(start);
