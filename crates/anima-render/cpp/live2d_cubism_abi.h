// SPDX-License-Identifier: MIT
// Cubism Core C ABI loader for the Live2D native backend.
//
// Two linkage modes, chosen at build time by build.rs:
//
//   * Compile-time (AIRI_HAS_CUBISM_SDK): the user-supplied Cubism SDK for
//     Native was found under AIRI_CUBISM_NATIVE_DIR, so this header includes
//     the real <Live2DCubismCore.h> and the function pointers below alias the
//     directly linked symbols. The Core binary is user-fetched after
//     accepting the Live2D terms (https://www.live2d.com/en/sdk/download/);
//     nothing here vendors, downloads, or links a Core that build.rs did not
//     find in the SDK tree.
//
//   * Runtime (the default on Linux): no Core is linked. Build.rs selects
//     AIRI_CUBISM_RUNTIME_LINUX from the Cargo target, not the build host.
//     `CubismCoreApi::resolve()` dlopens a user-placed Core named explicitly by
//     AIRI_CUBISM_CORE_LIB, or located under AIRI_CUBISM_NATIVE_DIR at the
//     well-known SDK paths below. It never guesses arbitrary system paths,
//     never downloads anything, and never fabricates a frame: when no Core
//     resolves, `loaded()` stays false and the backend fails loudly with
//     AIRI_LIVE2D_NO_CORE. Without a supported loader or linked SDK the same
//     API stays unavailable; no Linux-only header or lookup is compiled.
//
// The official header is reduced to the subset this backend drives. Types
// mirror Live2DCubismCore.h exactly (csmVector2 is { float X; float Y; }).

#ifndef AIRI_LIVE2D_CUBISM_ABI_H
#define AIRI_LIVE2D_CUBISM_ABI_H

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <string>
#include <utility>

#ifndef AIRI_CUBISM_RUNTIME_LINUX
#define AIRI_CUBISM_RUNTIME_LINUX 0
#endif

#if defined(AIRI_HAS_CUBISM_SDK)
#include <Live2DCubismCore.h>
#elif AIRI_CUBISM_RUNTIME_LINUX
#include <dlfcn.h>
#include <libgen.h>
#include <limits.h>
#include <unistd.h>
#endif

namespace airi_live2d_cubism {

// Alignment constraints (mirror csmAlignofMoc / csmAlignofModel).
constexpr std::size_t kAlignofMoc = 64;
constexpr std::size_t kAlignofModel = 16;

// Drawable constant-flag bits (mirror the csmBlend*/csmIs* enums).
constexpr uint8_t kBlendAdditive = 1 << 0;
constexpr uint8_t kBlendMultiplicative = 1 << 1;
constexpr uint8_t kIsDoubleSided = 1 << 2;
constexpr uint8_t kIsInvertedMask = 1 << 3;

// Drawable dynamic-flag bits (mirror csmIsVisible).
constexpr uint8_t kIsVisible = 1 << 0;

#if defined(AIRI_HAS_CUBISM_SDK)
// The SDK types are the real ones.
using Moc = csmMoc;
using Model = csmModel;
using Vector2 = csmVector2;
using Flags = csmFlags;
#else
// Opaque handles: the Core owns the moc/model memory layout.
struct Moc;
struct Model;

// Mirror of csmVector2 { float X; float Y; }.
struct Vector2 {
    float X;
    float Y;
};

using Flags = uint8_t;
#endif

// Function-pointer table matching the official Cubism Core C ABI. Every
// pointer is null until the Core resolves; `resolve()` fills all of them or
// none (a partial table is never exposed).
struct CubismCoreApi {
#if defined(AIRI_HAS_CUBISM_SDK)
    unsigned int (*csmGetVersion)() = &::csmGetVersion;
    Moc *(*csmReviveMocInPlace)(void *, unsigned int) = &::csmReviveMocInPlace;
    unsigned int (*csmGetSizeofModel)(const Moc *) = &::csmGetSizeofModel;
    Model *(*csmInitializeModelInPlace)(const Moc *, void *, unsigned int) =
        &::csmInitializeModelInPlace;
    void (*csmReadCanvasInfo)(const Model *, Vector2 *, Vector2 *, float *) =
        &::csmReadCanvasInfo;
    int (*csmGetParameterCount)(const Model *) = &::csmGetParameterCount;
    const char **(*csmGetParameterIds)(const Model *) = &::csmGetParameterIds;
    const float *(*csmGetParameterMinimumValues)(const Model *) =
        &::csmGetParameterMinimumValues;
    const float *(*csmGetParameterMaximumValues)(const Model *) =
        &::csmGetParameterMaximumValues;
    const float *(*csmGetParameterDefaultValues)(const Model *) =
        &::csmGetParameterDefaultValues;
    float *(*csmGetParameterValues)(Model *) = &::csmGetParameterValues;
    int (*csmGetDrawableCount)(const Model *) = &::csmGetDrawableCount;
    const Flags *(*csmGetDrawableConstantFlags)(const Model *) =
        &::csmGetDrawableConstantFlags;
    const Flags *(*csmGetDrawableDynamicFlags)(const Model *) =
        &::csmGetDrawableDynamicFlags;
    const int *(*csmGetDrawableTextureIndices)(const Model *) =
        &::csmGetDrawableTextureIndices;
    const int *(*csmGetDrawableRenderOrders)(const Model *) =
        &::csmGetDrawableRenderOrders;
    const float *(*csmGetDrawableOpacities)(const Model *) =
        &::csmGetDrawableOpacities;
    const int *(*csmGetDrawableMaskCounts)(const Model *) =
        &::csmGetDrawableMaskCounts;
    const int **(*csmGetDrawableMasks)(const Model *) = &::csmGetDrawableMasks;
    const int *(*csmGetDrawableVertexCounts)(const Model *) =
        &::csmGetDrawableVertexCounts;
    const Vector2 **(*csmGetDrawableVertexPositions)(const Model *) =
        &::csmGetDrawableVertexPositions;
    const Vector2 **(*csmGetDrawableVertexUvs)(const Model *) =
        &::csmGetDrawableVertexUvs;
    const int *(*csmGetDrawableIndexCounts)(const Model *) =
        &::csmGetDrawableIndexCounts;
    const uint16_t **(*csmGetDrawableVertexIndices)(const Model *) =
        &::csmGetDrawableVertexIndices;
    void (*csmResetDrawableDynamicFlags)(Model *) =
        &::csmResetDrawableDynamicFlags;
    void (*csmUpdateModel)(Model *) = &::csmUpdateModel;
#else
    unsigned int (*csmGetVersion)() = nullptr;
    Moc *(*csmReviveMocInPlace)(void *, unsigned int) = nullptr;
    unsigned int (*csmGetSizeofModel)(const Moc *) = nullptr;
    Model *(*csmInitializeModelInPlace)(const Moc *, void *, unsigned int) = nullptr;
    void (*csmReadCanvasInfo)(const Model *, Vector2 *, Vector2 *, float *) = nullptr;
    int (*csmGetParameterCount)(const Model *) = nullptr;
    const char **(*csmGetParameterIds)(const Model *) = nullptr;
    const float *(*csmGetParameterMinimumValues)(const Model *) = nullptr;
    const float *(*csmGetParameterMaximumValues)(const Model *) = nullptr;
    const float *(*csmGetParameterDefaultValues)(const Model *) = nullptr;
    float *(*csmGetParameterValues)(Model *) = nullptr;
    int (*csmGetDrawableCount)(const Model *) = nullptr;
    const Flags *(*csmGetDrawableConstantFlags)(const Model *) = nullptr;
    const Flags *(*csmGetDrawableDynamicFlags)(const Model *) = nullptr;
    const int *(*csmGetDrawableTextureIndices)(const Model *) = nullptr;
    const int *(*csmGetDrawableRenderOrders)(const Model *) = nullptr;
    const float *(*csmGetDrawableOpacities)(const Model *) = nullptr;
    const int *(*csmGetDrawableMaskCounts)(const Model *) = nullptr;
    const int **(*csmGetDrawableMasks)(const Model *) = nullptr;
    const int *(*csmGetDrawableVertexCounts)(const Model *) = nullptr;
    const Vector2 **(*csmGetDrawableVertexPositions)(const Model *) = nullptr;
    const Vector2 **(*csmGetDrawableVertexUvs)(const Model *) = nullptr;
    const int *(*csmGetDrawableIndexCounts)(const Model *) = nullptr;
    const uint16_t **(*csmGetDrawableVertexIndices)(const Model *) = nullptr;
    void (*csmResetDrawableDynamicFlags)(Model *) = nullptr;
    void (*csmUpdateModel)(Model *) = nullptr;
#endif

    // True when every required entry point resolved.
    bool loaded() const { return csmGetVersion != nullptr; }

#if !defined(AIRI_HAS_CUBISM_SDK) && AIRI_CUBISM_RUNTIME_LINUX
    // Resolve the Core now: an already-loaded table is reused only while the
    // env-named path still matches what was loaded; otherwise the handle is
    // closed and the (possibly new) path is dlopen'ed. Unsetting the env vars
    // unloads. Every required dlsym must succeed or the lookup is abandoned
    // (dlclose, zeroed table) and false is returned.
    bool resolve() {
        const std::string wanted = candidatePath();
        if (handle_ != nullptr && wanted == loaded_path_) {
            return loaded();
        }
        unload();
        loaded_path_ = wanted;
        if (wanted.empty()) {
            loaded_path_.clear();
            return false;
        }
        void *handle = ::dlopen(wanted.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (handle == nullptr) {
            loaded_path_.clear();
            return false;
        }
        CubismCoreApi next;
        if (!next.bind(handle)) {
            ::dlclose(handle);
            loaded_path_.clear();
            return false;
        }
        *this = std::move(next);
        loaded_path_ = wanted;
        return loaded();
    }

    // Release the dlopen'ed Core, if any, and zero the table.
    void unload() {
        if (handle_ != nullptr) {
            ::dlclose(handle_);
            handle_ = nullptr;
        }
        clearPointers();
        loaded_path_.clear();
    }
#elif defined(AIRI_HAS_CUBISM_SDK)
    // Compile-time linkage: the SDK was linked by build.rs, so the table
    // aliases the real entry points and is always loaded.
    bool resolve() { return loaded(); }
    void unload() {}
#else
    bool resolve() { return false; }
    void unload() {}
#endif

    CubismCoreApi() = default;
    CubismCoreApi(const CubismCoreApi &) = delete;
    CubismCoreApi &operator=(const CubismCoreApi &) = delete;

#if !defined(AIRI_HAS_CUBISM_SDK) && AIRI_CUBISM_RUNTIME_LINUX
    CubismCoreApi(CubismCoreApi &&other) noexcept { steal(other); }
    CubismCoreApi &operator=(CubismCoreApi &&other) noexcept {
        if (this != &other) {
            unload();
            copyPointers(other);
            handle_ = other.handle_;
            loaded_path_ = std::move(other.loaded_path_);
            other.handle_ = nullptr;
            other.clearPointers();
        }
        return *this;
    }
    ~CubismCoreApi() { unload(); }
#endif

private:
#if !defined(AIRI_HAS_CUBISM_SDK) && AIRI_CUBISM_RUNTIME_LINUX
    void steal(CubismCoreApi &other) {
        copyPointers(other);
        handle_ = other.handle_;
        loaded_path_ = std::move(other.loaded_path_);
        other.handle_ = nullptr;
        other.clearPointers();
    }

    void copyPointers(const CubismCoreApi &other) {
        csmGetVersion = other.csmGetVersion;
        csmReviveMocInPlace = other.csmReviveMocInPlace;
        csmGetSizeofModel = other.csmGetSizeofModel;
        csmInitializeModelInPlace = other.csmInitializeModelInPlace;
        csmReadCanvasInfo = other.csmReadCanvasInfo;
        csmGetParameterCount = other.csmGetParameterCount;
        csmGetParameterIds = other.csmGetParameterIds;
        csmGetParameterMinimumValues = other.csmGetParameterMinimumValues;
        csmGetParameterMaximumValues = other.csmGetParameterMaximumValues;
        csmGetParameterDefaultValues = other.csmGetParameterDefaultValues;
        csmGetParameterValues = other.csmGetParameterValues;
        csmGetDrawableCount = other.csmGetDrawableCount;
        csmGetDrawableConstantFlags = other.csmGetDrawableConstantFlags;
        csmGetDrawableDynamicFlags = other.csmGetDrawableDynamicFlags;
        csmGetDrawableTextureIndices = other.csmGetDrawableTextureIndices;
        csmGetDrawableRenderOrders = other.csmGetDrawableRenderOrders;
        csmGetDrawableOpacities = other.csmGetDrawableOpacities;
        csmGetDrawableMaskCounts = other.csmGetDrawableMaskCounts;
        csmGetDrawableMasks = other.csmGetDrawableMasks;
        csmGetDrawableVertexCounts = other.csmGetDrawableVertexCounts;
        csmGetDrawableVertexPositions = other.csmGetDrawableVertexPositions;
        csmGetDrawableVertexUvs = other.csmGetDrawableVertexUvs;
        csmGetDrawableIndexCounts = other.csmGetDrawableIndexCounts;
        csmGetDrawableVertexIndices = other.csmGetDrawableVertexIndices;
        csmResetDrawableDynamicFlags = other.csmResetDrawableDynamicFlags;
        csmUpdateModel = other.csmUpdateModel;
    }

    void clearPointers() {
        csmGetVersion = nullptr;
        csmReviveMocInPlace = nullptr;
        csmGetSizeofModel = nullptr;
        csmInitializeModelInPlace = nullptr;
        csmReadCanvasInfo = nullptr;
        csmGetParameterCount = nullptr;
        csmGetParameterIds = nullptr;
        csmGetParameterMinimumValues = nullptr;
        csmGetParameterMaximumValues = nullptr;
        csmGetParameterDefaultValues = nullptr;
        csmGetParameterValues = nullptr;
        csmGetDrawableCount = nullptr;
        csmGetDrawableConstantFlags = nullptr;
        csmGetDrawableDynamicFlags = nullptr;
        csmGetDrawableTextureIndices = nullptr;
        csmGetDrawableRenderOrders = nullptr;
        csmGetDrawableOpacities = nullptr;
        csmGetDrawableMaskCounts = nullptr;
        csmGetDrawableMasks = nullptr;
        csmGetDrawableVertexCounts = nullptr;
        csmGetDrawableVertexPositions = nullptr;
        csmGetDrawableVertexUvs = nullptr;
        csmGetDrawableIndexCounts = nullptr;
        csmGetDrawableVertexIndices = nullptr;
        csmResetDrawableDynamicFlags = nullptr;
        csmUpdateModel = nullptr;
    }

    // Bind every required entry point from `handle`. Returns false (leaving
    // this table zeroed) when any symbol is missing.
    bool bind(void *handle) {
        bool ok = true;
        const auto symbol = [&](const char *name) -> void * {
            void *p = ::dlsym(handle, name);
            if (p == nullptr) ok = false;
            return p;
        };
        csmGetVersion =
            reinterpret_cast<unsigned int (*)()>(symbol("csmGetVersion"));
        csmReviveMocInPlace = reinterpret_cast<Moc *(*)(void *, unsigned int)>(
            symbol("csmReviveMocInPlace"));
        csmGetSizeofModel =
            reinterpret_cast<unsigned int (*)(const Moc *)>(symbol("csmGetSizeofModel"));
        csmInitializeModelInPlace =
            reinterpret_cast<Model *(*)(const Moc *, void *, unsigned int)>(
                symbol("csmInitializeModelInPlace"));
        csmReadCanvasInfo = reinterpret_cast<void (*)(const Model *, Vector2 *, Vector2 *, float *)>(
            symbol("csmReadCanvasInfo"));
        csmGetParameterCount =
            reinterpret_cast<int (*)(const Model *)>(symbol("csmGetParameterCount"));
        csmGetParameterIds =
            reinterpret_cast<const char **(*)(const Model *)>(symbol("csmGetParameterIds"));
        csmGetParameterMinimumValues =
            reinterpret_cast<const float *(*)(const Model *)>(symbol("csmGetParameterMinimumValues"));
        csmGetParameterMaximumValues =
            reinterpret_cast<const float *(*)(const Model *)>(symbol("csmGetParameterMaximumValues"));
        csmGetParameterDefaultValues =
            reinterpret_cast<const float *(*)(const Model *)>(symbol("csmGetParameterDefaultValues"));
        csmGetParameterValues =
            reinterpret_cast<float *(*)(Model *)>(symbol("csmGetParameterValues"));
        csmGetDrawableCount =
            reinterpret_cast<int (*)(const Model *)>(symbol("csmGetDrawableCount"));
        csmGetDrawableConstantFlags =
            reinterpret_cast<const Flags *(*)(const Model *)>(symbol("csmGetDrawableConstantFlags"));
        csmGetDrawableDynamicFlags =
            reinterpret_cast<const Flags *(*)(const Model *)>(symbol("csmGetDrawableDynamicFlags"));
        csmGetDrawableTextureIndices =
            reinterpret_cast<const int *(*)(const Model *)>(symbol("csmGetDrawableTextureIndices"));
        csmGetDrawableRenderOrders =
            reinterpret_cast<const int *(*)(const Model *)>(symbol("csmGetDrawableRenderOrders"));
        csmGetDrawableOpacities =
            reinterpret_cast<const float *(*)(const Model *)>(symbol("csmGetDrawableOpacities"));
        csmGetDrawableMaskCounts =
            reinterpret_cast<const int *(*)(const Model *)>(symbol("csmGetDrawableMaskCounts"));
        csmGetDrawableMasks =
            reinterpret_cast<const int **(*)(const Model *)>(symbol("csmGetDrawableMasks"));
        csmGetDrawableVertexCounts =
            reinterpret_cast<const int *(*)(const Model *)>(symbol("csmGetDrawableVertexCounts"));
        csmGetDrawableVertexPositions =
            reinterpret_cast<const Vector2 **(*)(const Model *)>(symbol("csmGetDrawableVertexPositions"));
        csmGetDrawableVertexUvs =
            reinterpret_cast<const Vector2 **(*)(const Model *)>(symbol("csmGetDrawableVertexUvs"));
        csmGetDrawableIndexCounts =
            reinterpret_cast<const int *(*)(const Model *)>(symbol("csmGetDrawableIndexCounts"));
        csmGetDrawableVertexIndices =
            reinterpret_cast<const uint16_t **(*)(const Model *)>(symbol("csmGetDrawableVertexIndices"));
        csmResetDrawableDynamicFlags =
            reinterpret_cast<void (*)(Model *)>(symbol("csmResetDrawableDynamicFlags"));
        csmUpdateModel = reinterpret_cast<void (*)(Model *)>(symbol("csmUpdateModel"));
        if (!ok) {
            clearPointers();
            return false;
        }
        handle_ = handle;
        return loaded();
    }

    // The explicit Core path for this process: AIRI_CUBISM_CORE_LIB wins,
    // then the well-known SDK locations under AIRI_CUBISM_NATIVE_DIR, then
    // (unless AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP=1) the bundled app's own
    // directories. Only paths that exist are returned; no system library
    // paths are ever probed.
    static std::string candidatePath() {
        const char *lib = std::getenv("AIRI_CUBISM_CORE_LIB");
        if (lib != nullptr && lib[0] != '\0' && ::access(lib, R_OK) == 0) {
            return lib;
        }
        const char *dir = std::getenv("AIRI_CUBISM_NATIVE_DIR");
        if (dir != nullptr && dir[0] != '\0') {
            static const char *const suffixes[] = {
#if defined(AIRI_CUBISM_LINUX_X86_64)
                "/Core/lib/linux/x86_64/libLive2DCubismCore.so",
                "/Core/dll/linux/x86_64/libLive2DCubismCore.so",
#endif
                "/libLive2DCubismCore.so",
            };
            for (const char *suffix : suffixes) {
                std::string candidate = std::string(dir) + suffix;
                if (::access(candidate.c_str(), R_OK) == 0) {
                    return candidate;
                }
            }
        }
        const char *disable_bundled =
            std::getenv("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP");
        if (disable_bundled != nullptr &&
            std::string(disable_bundled) == "1") {
            return std::string();
        }
        // Bundled: sibling of the shared library hosting this code, i.e.
        // <bundle>/lib/libLive2DCubismCore.so for a Flutter Linux bundle.
        Dl_info dlinfo{};
        if (::dladdr(reinterpret_cast<const void *>(&candidatePath),
                     &dlinfo) != 0 &&
            dlinfo.dli_fname != nullptr && dlinfo.dli_fname[0] != '\0') {
            std::string fname = dlinfo.dli_fname;
            const char *own_dir = ::dirname(fname.data());
            if (own_dir != nullptr && own_dir[0] != '\0') {
                std::string candidate =
                    std::string(own_dir) + "/libLive2DCubismCore.so";
                if (::access(candidate.c_str(), R_OK) == 0) {
                    return candidate;
                }
            }
        }
        // Bundled: sibling lib/ of the running executable
        // (<exe_dir>/lib/libLive2DCubismCore.so, then <exe_dir>/...).
        char exe_buf[PATH_MAX];
        const ssize_t exe_len =
            ::readlink("/proc/self/exe", exe_buf, sizeof(exe_buf) - 1);
        if (exe_len > 0) {
            exe_buf[exe_len] = '\0';
            std::string exe_path(exe_buf);
            const char *exe_dir = ::dirname(exe_path.data());
            if (exe_dir != nullptr && exe_dir[0] != '\0') {
                const std::string base = exe_dir;
                const std::string candidates[] = {
                    base + "/lib/libLive2DCubismCore.so",
                    base + "/libLive2DCubismCore.so",
                };
                for (const std::string &candidate : candidates) {
                    if (::access(candidate.c_str(), R_OK) == 0) {
                        return candidate;
                    }
                }
            }
        }
        return std::string();
    }

    void *handle_ = nullptr;
    std::string loaded_path_;
#endif
};

// The process-wide runtime loader. A function-local static keeps one table
// (and one dlopen handle) per process; `resolve()` re-evaluates the env vars
// on every call so a path change — or unsetting them — is honoured.
inline CubismCoreApi &cubismCore() {
    static CubismCoreApi api;
    return api;
}

} // namespace airi_live2d_cubism

#endif // AIRI_LIVE2D_CUBISM_ABI_H
