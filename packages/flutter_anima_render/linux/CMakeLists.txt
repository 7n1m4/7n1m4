# See: https://github.com/flutter/flutter/blob/master/packages/flutter_tools/templates/plugin_shared/linux.tmpl/CMakeLists.txt.tmpl
cmake_minimum_required(VERSION 3.10)
set(PROJECT_NAME "flutter_anima_render")
project(${PROJECT_NAME} LANGUAGES CXX)

# This value is used when generating builds using this plugin, so it must
# not be changed
set(PLUGIN_NAME "${PROJECT_NAME}_plugin")

add_library(${PLUGIN_NAME} SHARED
  "flutter_anima_render_plugin.cc"
  "plugin_controller.cc"
)
apply_standard_settings(${PLUGIN_NAME})
set_target_properties(${PLUGIN_NAME} PROPERTIES CXX_VISIBILITY_PRESET hidden)
target_compile_features(${PLUGIN_NAME} PRIVATE cxx_std_17)

find_package(PkgConfig REQUIRED)
pkg_check_modules(GTK REQUIRED IMPORTED_TARGET gtk+-3.0)
pkg_check_modules(GLIB REQUIRED IMPORTED_TARGET glib-2.0)

target_include_directories(${PLUGIN_NAME} PRIVATE
  "${CMAKE_CURRENT_SOURCE_DIR}/include"
  "${CMAKE_CURRENT_SOURCE_DIR}/../../../crates/anima-render/cpp"
)
# `dl` is required so the runtime `dlopen`/`dlsym` in `live2d_backend.cpp`
# resolves cleanly on Linux.
target_link_libraries(${PLUGIN_NAME} PRIVATE PkgConfig::GTK ${GLIB_LIBRARIES} ${CMAKE_DL_LIBS})

# The frozen C ABI (`crates/anima-render/cpp/render_contract.h`) and the Rust
# driver it dispatches into. From the repository root, run
# `cargo build --locked -p anima-render --lib` (add `--release` for release).
# Cargo produces
# `target/<profile>/libanima_render.a`; the crate's build script leaves the C++
# backends in `target/<profile>/build/anima-render-*/out`. Both are required:
# the C ABI entry points live in the Rust archive, the C++ dispatch in the cc
# archives.
get_filename_component(ANIMA_PLUGIN_DIR "${CMAKE_CURRENT_SOURCE_DIR}" REALPATH)
get_filename_component(ANIMA_REPO_ROOT "${ANIMA_PLUGIN_DIR}/../../.." REALPATH)
set(ANIMA_CARGO_TARGET_DIR "${ANIMA_REPO_ROOT}/target")

set(ANIMA_STATICLIB "")
foreach(profile debug release)
  if(NOT ANIMA_STATICLIB)
    set(candidate "${ANIMA_CARGO_TARGET_DIR}/${profile}/libanima_render.a")
    if(EXISTS "${candidate}")
      set(ANIMA_STATICLIB "${candidate}")
      set(ANIMA_BUILD_OUT_DIR "${ANIMA_CARGO_TARGET_DIR}/${profile}/build")
    endif()
  endif()
endforeach()
if(NOT ANIMA_STATICLIB)
  message(FATAL_ERROR
    "libanima_render.a not found under ${ANIMA_CARGO_TARGET_DIR}. "
    "Run `cargo build --locked -p anima-render --lib` from ${ANIMA_REPO_ROOT} "
    "(add `--release` for a release build).")
endif()

file(GLOB ANIMA_BACKEND_ARCHIVES "${ANIMA_BUILD_OUT_DIR}/anima-render-*/out")
set(ANIMA_LINK_LIBRARIES "${ANIMA_STATICLIB}")
foreach(archive_dir ${ANIMA_BACKEND_ARCHIVES})
  list(APPEND ANIMA_LINK_LIBRARIES
    "${archive_dir}/libairi_render_backends.a"
    "${archive_dir}/libairi_spine_cpp.a"
  )
endforeach()

# Optional user-fetched Cubism Core. `AIRI_CUBISM_NATIVE_DIR` (env) is the
# highest-priority source; when unset, the git-ignored local dev cache
# `${ANIMA_REPO_ROOT}/.cache/cubism-native` is used if it exists (unless
# `AIRI_CUBISM_DISABLE_CACHE=1`). A static `.a` embeds directly into
# `libflutter_anima_render_plugin.so`; a shared `.so` is linked AND bundled
# into `bundle/lib/` so the Flutter Linux bundle is self-contained.
# Otherwise the Live2D backend falls back to runtime `dlopen`, or to its
# loud stub ("Cubism Core not present"). This never fails the build when
# no Core is present (default clean repo).
set(AIRI_CUBISM_NATIVE_DIR "")
if(DEFINED ENV{AIRI_CUBISM_NATIVE_DIR} AND NOT "$ENV{AIRI_CUBISM_NATIVE_DIR}" STREQUAL "")
  set(AIRI_CUBISM_NATIVE_DIR "$ENV{AIRI_CUBISM_NATIVE_DIR}")
elseif(EXISTS "${ANIMA_REPO_ROOT}/.cache/cubism-native" AND NOT "$ENV{AIRI_CUBISM_DISABLE_CACHE}" STREQUAL "1")
  set(AIRI_CUBISM_NATIVE_DIR "${ANIMA_REPO_ROOT}/.cache/cubism-native")
endif()
set(flutter_anima_render_bundled_libraries "" PARENT_SCOPE)
if(NOT "${AIRI_CUBISM_NATIVE_DIR}" STREQUAL "")
  set(ANIMA_CUBISM_CORE_A "")
  set(ANIMA_CUBISM_CORE_SO "")
  foreach(candidate
    "${AIRI_CUBISM_NATIVE_DIR}/Core/lib/linux/x86_64/libLive2DCubismCore.a"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/lib/libLive2DCubismCore.a"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/dll/linux/x86_64/libLive2DCubismCore.a"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/dll/libLive2DCubismCore.a"
    "${AIRI_CUBISM_NATIVE_DIR}/lib/libLive2DCubismCore.a")
    if(NOT ANIMA_CUBISM_CORE_A AND EXISTS "${candidate}")
      set(ANIMA_CUBISM_CORE_A "${candidate}")
    endif()
  endforeach()
  foreach(candidate
    "${AIRI_CUBISM_NATIVE_DIR}/Core/lib/linux/x86_64/libLive2DCubismCore.so"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/lib/libLive2DCubismCore.so"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/dll/linux/x86_64/libLive2DCubismCore.so"
    "${AIRI_CUBISM_NATIVE_DIR}/Core/dll/libLive2DCubismCore.so"
    "${AIRI_CUBISM_NATIVE_DIR}/lib/libLive2DCubismCore.so"
    "${AIRI_CUBISM_NATIVE_DIR}/libLive2DCubismCore.so")
    if(NOT ANIMA_CUBISM_CORE_SO AND EXISTS "${candidate}")
      set(ANIMA_CUBISM_CORE_SO "${candidate}")
    endif()
  endforeach()
  if(ANIMA_CUBISM_CORE_A)
    list(APPEND ANIMA_LINK_LIBRARIES "${ANIMA_CUBISM_CORE_A}")
  elseif(ANIMA_CUBISM_CORE_SO)
    list(APPEND ANIMA_LINK_LIBRARIES "${ANIMA_CUBISM_CORE_SO}")
    set(flutter_anima_render_bundled_libraries "${ANIMA_CUBISM_CORE_SO}" PARENT_SCOPE)
  endif()
endif()

target_link_libraries(${PLUGIN_NAME} PRIVATE ${ANIMA_LINK_LIBRARIES})

target_compile_definitions(${PLUGIN_NAME} PRIVATE FLUTTER_PLUGIN_IMPL)
target_include_directories(${PLUGIN_NAME} INTERFACE
  "${CMAKE_CURRENT_SOURCE_DIR}/include")
target_link_libraries(${PLUGIN_NAME} PRIVATE flutter)
target_link_libraries(${PLUGIN_NAME} PRIVATE PkgConfig::GTK)

# `flutter_anima_render_bundled_libraries` is set (PARENT_SCOPE) in the
# Cubism Core block above when a shared Core must be copied into
# `bundle/lib/`; otherwise it stays "".