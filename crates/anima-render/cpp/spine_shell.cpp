// SPDX-License-Identifier: MIT
// C ABI shell over the vendored spine-cpp runtime. See spine_shell.h.

#include "spine_shell.h"
#include "render_contract_internal.h"

#include <spine/Animation.h>
#include <spine/AnimationState.h>
#include <spine/AnimationStateData.h>
#include <spine/Atlas.h>
#include <spine/AtlasAttachmentLoader.h>
#include <spine/Attachment.h>
#include <spine/BlendMode.h>
#include <spine/MeshAttachment.h>
#include <spine/RegionAttachment.h>
#include <spine/Skeleton.h>
#include <spine/SkeletonBinary.h>
#include <spine/SkeletonData.h>
#include <spine/SkeletonJson.h>
#include <spine/Slot.h>
#include <spine/SlotData.h>
#include <spine/TextureRegion.h>
#include <spine/Bone.h>
#include <spine/Skin.h>
#include <spine/VertexAttachment.h>

#if defined(AIRI_SPINE_42)
#include <spine/Physics.h>
#endif


// spine-cpp expects the engine integration to provide the default
// extension factory; we use the bundled DefaultSpineExtension.
namespace spine {
SpineExtension *getDefaultExtension() {
    return new DefaultSpineExtension();
}
} // namespace spine
#include <cctype>
#include <cmath>
#include <cstring>
#include <string>
#include <vector>

struct airi_spine_session {
    spine::Atlas *atlas = nullptr;
    spine::SkeletonData *skeletonData = nullptr;
    spine::Skeleton *skeleton = nullptr;
    spine::AnimationStateData *stateData = nullptr;
    spine::AnimationState *state = nullptr;
    std::string lastError;
    std::string version;
    float boundsX = 0, boundsY = 0, boundsW = 0, boundsH = 0;
    std::string mouthSlotName;
    float lipSync = 0.0f;
    float animationSpeed = 1.0f;
    float renderScale = 1.0f;
    SpineFrame frame;
};

// Tiny RTTI helper local to the shell for spine-cpp's custom RTTI.
static bool rttiIsExact(spine::Attachment *attachment, const spine::RTTI &rtti) {
    return attachment && attachment->getRTTI().isExactly(rtti);
}

namespace {

struct AttachmentPaint {
    spine::TextureRegion *textureRegion;   // always an AtlasRegion in practice
    float alpha; // skeleton * slot * attachment
    int32_t blendMode;
};

bool resolvePaint(spine::Skeleton &skeleton, spine::Slot &slot, spine::Attachment *attachment, AttachmentPaint *out, const std::string &mouthSlotName, float lipSync) {

    float alpha = skeleton.getColor().a * slot.getColor().a;
    if (rttiIsExact(attachment, spine::RegionAttachment::rtti)) {
        auto *regionAttachment = static_cast<spine::RegionAttachment *>(attachment);
        alpha *= regionAttachment->getColor().a;
        out->textureRegion = regionAttachment->getRegion();
    } else if (rttiIsExact(attachment, spine::MeshAttachment::rtti)) {
        auto *mesh = static_cast<spine::MeshAttachment *>(attachment);
        alpha *= mesh->getColor().a;
        out->textureRegion = mesh->getRegion();
    } else {
        return false; // boundingbox / clipping / point / path are not drawable
    }
    if (!out->textureRegion || alpha <= 0.0f) return false;
    out->alpha = alpha;
    out->blendMode = (int32_t) slot.getData().getBlendMode();
    if (lipSync > 0.0f && !mouthSlotName.empty() && slot.getData().getName() == spine::String(mouthSlotName.c_str())) { out->alpha *= lipSync; }
    return true;
}

void appendDraw(std::vector<airi_render_draw> &draws,
                const AttachmentPaint &paint,
                uint32_t vertexOffset,
                uint32_t vertexCount,
                uint32_t indexOffset,
                uint32_t indexCount) {
    airi_render_draw draw{};
    // Atlas-created texture regions are AtlasRegion instances; page index is
    // how the renderer pairs draws with extracted texture files.
    draw.page = static_cast<uint32_t>(static_cast<spine::AtlasRegion *>(paint.textureRegion)->page->index);
    draw.blend = paint.blendMode;
    draw.alpha = paint.alpha;
    draw.vertex_offset = vertexOffset;
    draw.vertex_count = vertexCount;
    draw.index_offset = indexOffset;
    draw.index_count = indexCount;
    draws.push_back(draw);
}

void buildSessionDraws(airi_spine_session *session, SpineFrame *out) {
    out->vertices.clear();
    out->indices.clear();
    out->draws.clear();
    if (!session || !session->skeleton || !session->atlas) return;

    spine::Skeleton &skeleton = *session->skeleton;
    const auto &drawOrder = skeleton.getDrawOrder();
    for (size_t i = 0; i < drawOrder.size(); ++i) {
        spine::Slot *slot = drawOrder[i];
        if (!slot) continue;
        spine::Attachment *attachment = slot->getAttachment();
        if (!attachment) continue;
        if (!slot->getBone().isActive()) continue;

        AttachmentPaint paint{};
        if (!resolvePaint(skeleton, *slot, attachment, &paint, session->mouthSlotName, session->lipSync)) continue;

        const uint32_t baseVertex = (uint32_t) out->vertices.size();
        const uint32_t baseIndex = (uint32_t) out->indices.size();

        if (rttiIsExact(attachment, spine::RegionAttachment::rtti)) {
            // Vertex buffer layout matches spine-cpp's software renderer:
            // world vertices [BR, BL, UL, UR] zipped with getUVs() as-is;
            // quad indices [0,1,2, 2,3,0].
            auto *regionAttachment = static_cast<spine::RegionAttachment *>(attachment);
            float worldVerts[8];
            regionAttachment->computeWorldVertices(*slot, worldVerts, 0, 2);
            auto &uvs = regionAttachment->getUVs();
            if (uvs.size() < 8) continue;

            for (int v = 0; v < 4; ++v) {
                airi_render_vertex outVertex{};
                outVertex.x = worldVerts[v * 2 + 0];
                outVertex.y = worldVerts[v * 2 + 1];
                outVertex.u = uvs[v * 2 + 0];
                outVertex.v = uvs[v * 2 + 1];
                out->vertices.push_back(outVertex);
            }
            const uint16_t tris[6] = {0, 1, 2, 2, 3, 0};
            for (uint16_t t : tris) out->indices.push_back(t + baseVertex);

            appendDraw(out->draws, paint,
                       baseVertex, 4, baseIndex, 6);
        } else if (rttiIsExact(attachment, spine::MeshAttachment::rtti)) {
            auto *mesh = static_cast<spine::MeshAttachment *>(attachment);
            spine::Vector<float> worldVerts;
            const size_t worldValues = mesh->getWorldVerticesLength();
            worldVerts.setSize(worldValues, 0.0f);
            mesh->computeWorldVertices(*slot, 0, worldValues, worldVerts.buffer(), 0, 2);
            auto &uvs = mesh->getUVs();
            auto &triangles = mesh->getTriangles();
            const size_t vertexCount = worldValues / 2;
            if (vertexCount == 0 || uvs.size() < vertexCount * 2 || triangles.size() == 0) continue;

            for (size_t v = 0; v < vertexCount; ++v) {
                airi_render_vertex outVertex{};
                outVertex.x = worldVerts[v * 2 + 0];
                outVertex.y = worldVerts[v * 2 + 1];
                outVertex.u = uvs[v * 2 + 0];
                outVertex.v = uvs[v * 2 + 1];
                out->vertices.push_back(outVertex);
            }
            for (size_t t = 0; t < triangles.size(); ++t) {
                out->indices.push_back(triangles[t] + baseVertex);
            }

            appendDraw(out->draws, paint,
                       baseVertex, (uint32_t) vertexCount, baseIndex, (uint32_t) triangles.size());
        }
        // Clipping attachments are intentionally not honored yet; slots keep
        // drawing with their normal triangles. See docs/phase-notes/p4-spine.md.
    }
}

// Strict RFC 8259 JSON pre-validator run before spine-cpp's `Json` parser.
// Vendored spine-cpp calls `assert(value)` inside `Json::Json(const char*)`
// on any syntax error (aborting the process) and dereferences `bones->_size`
// without checking whether `"bones"` is present. Validating here lets
// malformed/non-JSON/truncated skeleton input fail gracefully with rc=0 and a
// descriptive `lastError`.
class SpineJsonValidator {
public:
    SpineJsonValidator(const char *data, size_t len) : data_(data), len_(len) {}

    bool validate(std::string &error) {
        for (size_t i = 0; i < len_; ++i) {
            if (data_[i] == '\0') {
                error = "Invalid skeleton JSON: embedded NUL byte";
                return false;
            }
        }
        skipWs();
        if (pos_ >= len_) {
            error = "Invalid skeleton JSON: empty input";
            return false;
        }
        if (data_[pos_] != '{') {
            error = "Invalid skeleton JSON: root must be a JSON object";
            return false;
        }
        bool hasBonesArray = false;
        if (!parseObject(0, &hasBonesArray, error)) {
            return false;
        }
        skipWs();
        if (pos_ != len_) {
            error = "Invalid skeleton JSON: trailing content after root object";
            return false;
        }
        if (!hasBonesArray) {
            error = "Invalid skeleton JSON: missing required 'bones' array";
            return false;
        }
        return true;
    }

private:
    static constexpr int kMaxDepth = 128;

    const char *data_;
    size_t len_;
    size_t pos_ = 0;

    void skipWs() {
        while (pos_ < len_) {
            unsigned char c = static_cast<unsigned char>(data_[pos_]);
            if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
                ++pos_;
            } else {
                break;
            }
        }
    }

    static bool isHex(char c) {
        return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    }

    bool parseString(std::string *outRawKey, std::string &error) {
        if (pos_ >= len_ || data_[pos_] != '"') {
            error = "Invalid skeleton JSON: expected string";
            return false;
        }
        ++pos_;
        size_t start = pos_;
        bool hasEscape = false;
        while (pos_ < len_) {
            unsigned char c = static_cast<unsigned char>(data_[pos_]);
            if (c == '"') {
                if (outRawKey) {
                    if (!hasEscape) {
                        outRawKey->assign(data_ + start, pos_ - start);
                    } else {
                        outRawKey->clear();
                    }
                }
                ++pos_;
                return true;
            }
            if (c < 0x20) {
                error = "Invalid skeleton JSON: unescaped control character in string";
                return false;
            }
            if (c == '\\') {
                hasEscape = true;
                ++pos_;
                if (pos_ >= len_) {
                    error = "Invalid skeleton JSON: unterminated escape sequence";
                    return false;
                }
                char esc = data_[pos_];
                switch (esc) {
                    case '"': case '\\': case '/': case 'b':
                    case 'f': case 'n': case 'r': case 't':
                        ++pos_;
                        break;
                    case 'u':
                        if (pos_ + 4 >= len_) {
                            error = "Invalid skeleton JSON: truncated unicode escape";
                            return false;
                        }
                        for (int k = 1; k <= 4; ++k) {
                            if (!isHex(data_[pos_ + k])) {
                                error = "Invalid skeleton JSON: invalid unicode escape";
                                return false;
                            }
                        }
                        pos_ += 5;
                        break;
                    default:
                        error = "Invalid skeleton JSON: invalid escape character";
                        return false;
                }
            } else {
                ++pos_;
            }
        }
        error = "Invalid skeleton JSON: unterminated string";
        return false;
    }

    bool parseNumber(std::string &error) {
        if (pos_ < len_ && data_[pos_] == '-') ++pos_;
        if (pos_ >= len_ || data_[pos_] < '0' || data_[pos_] > '9') {
            error = "Invalid skeleton JSON: malformed number";
            return false;
        }
        while (pos_ < len_ && data_[pos_] >= '0' && data_[pos_] <= '9') ++pos_;
        if (pos_ < len_ && data_[pos_] == '.') {
            ++pos_;
            if (pos_ >= len_ || data_[pos_] < '0' || data_[pos_] > '9') {
                error = "Invalid skeleton JSON: malformed fractional number";
                return false;
            }
            while (pos_ < len_ && data_[pos_] >= '0' && data_[pos_] <= '9') ++pos_;
        }
        if (pos_ < len_ && (data_[pos_] == 'e' || data_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < len_ && (data_[pos_] == '+' || data_[pos_] == '-')) ++pos_;
            if (pos_ >= len_ || data_[pos_] < '0' || data_[pos_] > '9') {
                error = "Invalid skeleton JSON: malformed exponent";
                return false;
            }
            while (pos_ < len_ && data_[pos_] >= '0' && data_[pos_] <= '9') ++pos_;
        }
        return true;
    }

    bool parseLiteral(const char *lit, size_t litLen, std::string &error) {
        if (pos_ + litLen > len_ || std::memcmp(data_ + pos_, lit, litLen) != 0) {
            error = "Invalid skeleton JSON: invalid token";
            return false;
        }
        pos_ += litLen;
        return true;
    }

    bool parseArray(int depth, std::string &error) {
        if (depth >= kMaxDepth) {
            error = "Invalid skeleton JSON: nesting depth exceeded";
            return false;
        }
        ++pos_; // consume '['
        skipWs();
        if (pos_ < len_ && data_[pos_] == ']') {
            ++pos_;
            return true;
        }
        for (;;) {
            if (!parseValue(depth + 1, error)) return false;
            skipWs();
            if (pos_ >= len_) {
                error = "Invalid skeleton JSON: unterminated array";
                return false;
            }
            if (data_[pos_] == ']') {
                ++pos_;
                return true;
            }
            if (data_[pos_] != ',') {
                error = "Invalid skeleton JSON: expected ',' or ']' in array";
                return false;
            }
            ++pos_;
            skipWs();
        }
    }

    bool parseObject(int depth, bool *outHasBonesArray, std::string &error) {
        if (depth >= kMaxDepth) {
            error = "Invalid skeleton JSON: nesting depth exceeded";
            return false;
        }
        ++pos_; // consume '{'
        skipWs();
        if (pos_ < len_ && data_[pos_] == '}') {
            ++pos_;
            return true;
        }
        std::string key;
        for (;;) {
            if (!parseString(outHasBonesArray ? &key : nullptr, error)) return false;
            skipWs();
            if (pos_ >= len_ || data_[pos_] != ':') {
                error = "Invalid skeleton JSON: expected ':' after object key";
                return false;
            }
            ++pos_;
            skipWs();
            bool isBonesKey = outHasBonesArray && key == "bones";
            if (isBonesKey && pos_ < len_ && data_[pos_] == '[') {
                *outHasBonesArray = true;
            }
            if (!parseValue(depth + 1, error)) return false;
            skipWs();
            if (pos_ >= len_) {
                error = "Invalid skeleton JSON: unterminated object";
                return false;
            }
            if (data_[pos_] == '}') {
                ++pos_;
                return true;
            }
            if (data_[pos_] != ',') {
                error = "Invalid skeleton JSON: expected ',' or '}' in object";
                return false;
            }
            ++pos_;
            skipWs();
        }
    }

    bool parseValue(int depth, std::string &error) {
        skipWs();
        if (pos_ >= len_) {
            error = "Invalid skeleton JSON: unexpected end of input";
            return false;
        }
        switch (data_[pos_]) {
            case '{': return parseObject(depth, nullptr, error);
            case '[': return parseArray(depth, error);
            case '"': return parseString(nullptr, error);
            case 't': return parseLiteral("true", 4, error);
            case 'f': return parseLiteral("false", 5, error);
            case 'n': return parseLiteral("null", 4, error);
            case '-':
            case '0': case '1': case '2': case '3': case '4':
            case '5': case '6': case '7': case '8': case '9':
                return parseNumber(error);
            default:
                error = "Invalid skeleton JSON: unexpected token";
                return false;
        }
    }
};

bool validateSpineSkeletonJson(const uint8_t *skel, size_t skel_len, std::string &error) {
    SpineJsonValidator validator(reinterpret_cast<const char *>(skel), skel_len);
    return validator.validate(error);
}

} // namespace

static std::string toStdString(const spine::String &s) {
    const char *buf = s.buffer();
    return buf ? std::string(buf) : std::string();
}

extern "C" airi_spine_session *airi_spine_create(void) {
    return new airi_spine_session();
}

extern "C" void airi_spine_destroy(airi_spine_session *session) {
    if (!session) return;
    delete session->state;
    delete session->stateData;
    delete session->skeleton;
    delete session->skeletonData;
    delete session->atlas;
    delete session;
}

extern "C" int32_t airi_spine_load(airi_spine_session *session,
                                   const uint8_t *skel, size_t skel_len, int32_t skel_is_binary,
                                   const char *atlas_text, size_t atlas_len) {
    if (!session || !skel || skel_len == 0 || !atlas_text) {
        if (session) session->lastError = "airi_spine_load: null argument";
        return 0;
    }
    session->lastError.clear();

    // Fresh load; drop any previous runtime state.
    delete session->state;
    delete session->stateData;
    delete session->skeleton;
    delete session->skeletonData;
    delete session->atlas;
    session->state = nullptr;
    session->stateData = nullptr;
    session->skeleton = nullptr;
    session->skeletonData = nullptr;
    session->atlas = nullptr;

    auto *atlas = new spine::Atlas(atlas_text, (int) atlas_len, "", nullptr, /* createTexture */ false);
    if (atlas->getRegions().size() == 0) {
        session->lastError = "atlas parsed but contains no regions";
        session->atlas = atlas; // keep for destroy symmetry; counts remain 0
        return 0;
    }
    session->atlas = atlas;

    spine::AtlasAttachmentLoader attachmentLoader(atlas);

    spine::SkeletonData *skeletonData = nullptr;
    if (skel_is_binary) {
        spine::SkeletonBinary binary(&attachmentLoader);
        skeletonData = binary.readSkeletonData(skel, (int) skel_len);
        if (!skeletonData) {
            const char *err = binary.getError().buffer();
            session->lastError = err && *err ? err : "SkeletonBinary failed to parse skeleton";
            return 0;
        }
    } else {
        std::string jsonErr;
        if (!validateSpineSkeletonJson(skel, skel_len, jsonErr)) {
            session->lastError = jsonErr;
            return 0;
        }
        // SkeletonJson requires NUL-terminated input.
        std::string json((const char *) skel, skel_len);
        spine::SkeletonJson jsonReader(&attachmentLoader);
        skeletonData = jsonReader.readSkeletonData(json.c_str());
        if (!skeletonData) {
            const char *err = jsonReader.getError().buffer();
            session->lastError = err && *err ? err : "SkeletonJson failed to parse skeleton";
            return 0;
        }
    }
    session->skeletonData = skeletonData;
    session->version = toStdString(skeletonData->getVersion());
    session->boundsX = skeletonData->getX();
    session->boundsY = skeletonData->getY();
    session->boundsW = skeletonData->getWidth();
    session->boundsH = skeletonData->getHeight();

    auto *skeleton = new spine::Skeleton(skeletonData);
    skeleton->setToSetupPose();
    session->skeleton = skeleton;

    session->stateData = new spine::AnimationStateData(skeletonData);
    session->stateData->setDefaultMix(0.2f);
    session->state = new spine::AnimationState(session->stateData);

    // Lip-sync modulates a slot's alpha, but the frozen render contract has
    // no mouth-slot argument. Resolve it from the skeleton once at load, so
    // `airi_spine_set_lip_sync` actually reaches an attachment. Candidate
    // names follow the stage-ui-spine Model.vue convention; a skeleton with
    // no mouth slot simply keeps lip-sync inert (never a faked mouth).
    static const char *kMouthSlots[] = {
        "mouth", "mouth_open", "mouthOpen", "Mouth", "MOUTH", "jaw", "あ",
    };
    auto &slots = skeletonData->getSlots();
    for (const char *candidate : kMouthSlots) {
        bool found = false;
        for (size_t i = 0; i < slots.size(); ++i) {
            if (slots[i] && slots[i]->getName() == spine::String(candidate)) {
                found = true;
                break;
            }
        }
        if (found) {
            session->mouthSlotName = candidate;
            break;
        }
    }
    return 1;
}

extern "C" const char *airi_spine_last_error(airi_spine_session *session) {
    return session ? session->lastError.c_str() : "";
}

extern "C" const char *airi_spine_version(airi_spine_session *session) {
    return session ? session->version.c_str() : "";
}

extern "C" void airi_spine_bounds(airi_spine_session *session, float *x, float *y, float *width, float *height) {
    if (!session) return;
    if (x) *x = session->boundsX;
    if (y) *y = session->boundsY;
    if (width) *width = session->boundsW;
    if (height) *height = session->boundsH;
}

extern "C" size_t airi_spine_skin_count(airi_spine_session *session) {
    if (!session || !session->skeletonData) return 0;
    return session->skeletonData->getSkins().size();
}

extern "C" const char *airi_spine_skin_name(airi_spine_session *session, size_t index) {
    if (!session || !session->skeletonData) return "";
    auto &skins = session->skeletonData->getSkins();
    if (index >= skins.size()) return "";
    return skins[index]->getName().buffer();
}

extern "C" int32_t airi_spine_set_skin(airi_spine_session *session, const char *name) {
    if (!session || !session->skeleton || !session->skeletonData || !name || !*name) return 0;
    spine::String skinName(name);
    // Skeleton::setSkin silently no-ops on unknown names; validate first so
    // the bridge can report honestly.
    if (!session->skeletonData->findSkin(skinName)) return 0;
    session->skeleton->setSkin(skinName);
    session->skeleton->setSlotsToSetupPose();
    return 1;
}

extern "C" size_t airi_spine_animation_count(const airi_spine_session *session) {
    if (!session || !session->skeletonData) return 0;
    return session->skeletonData->getAnimations().size();
}

extern "C" const char *airi_spine_animation_name(const airi_spine_session *session, size_t index) {
    if (!session || !session->skeletonData) return "";
    auto &animations = session->skeletonData->getAnimations();
    if (index >= animations.size()) return "";
    return animations[index]->getName().buffer();
}

const char *airi_spine_animation_name(airi_spine_session *session, size_t index, float *duration_out) {
    if (!session || !session->skeletonData) return "";
    auto &animations = session->skeletonData->getAnimations();
    if (index >= animations.size()) return "";
    spine::Animation *animation = animations[index];
    if (duration_out) *duration_out = animation->getDuration();
    return animation->getName().buffer();
}

extern "C" int airi_spine_has_animation(const airi_spine_session *session, const char *name) {
    if (!session || !session->skeletonData || !name || !*name) return 0;
    if (session->skeletonData->findAnimation(spine::String(name))) return 1;
    const std::string wanted(name);
    auto &animations = session->skeletonData->getAnimations();
    for (size_t a = 0; a < animations.size(); ++a) {
        spine::Animation *animation = animations[a];
        if (!animation) continue;
        const char *candidate = animation->getName().buffer();
        if (!candidate) continue;
        const std::string have(candidate);
        if (have.size() != wanted.size()) continue;
        bool equal = true;
        for (size_t i = 0; i < have.size(); ++i) {
            if (std::tolower((unsigned char) have[i]) != std::tolower((unsigned char) wanted[i])) {
                equal = false;
                break;
            }
        }
        if (equal) return 1;
    }
    return 0;
}

extern "C" void airi_spine_set_animation_speed(airi_spine_session *session, float speed) {
    if (!session || !std::isfinite(speed)) return;
    if (speed < 0.0f) speed = 0.0f;
    if (speed > 16.0f) speed = 16.0f;
    session->animationSpeed = speed;
}

extern "C" float airi_spine_get_animation_speed(const airi_spine_session *session) {
    return session ? session->animationSpeed : 1.0f;
}

extern "C" void airi_spine_set_render_scale(airi_spine_session *session, float scale) {
    if (!session || !std::isfinite(scale)) return;
    if (scale < 0.1f) scale = 0.1f;
    if (scale > 4.0f) scale = 4.0f;
    session->renderScale = scale;
}

extern "C" float airi_spine_get_render_scale(const airi_spine_session *session) {
    return session ? session->renderScale : 1.0f;
}

extern "C" int32_t airi_spine_set_animation(airi_spine_session *session, size_t track, const char *name, int32_t loop) {
    if (!session || !session->state || !session->skeletonData || !name || !*name) return 0;
    if (!session->skeletonData->findAnimation(spine::String(name))) return 0;
    session->state->setAnimation(track, spine::String(name), loop != 0);
    return 1;
}

extern "C" int32_t airi_spine_play_motion(airi_spine_session *session, const char *name,
                                         int32_t loop, float mix_duration, float time_scale) {
    if (!session || !session->state || !session->skeletonData || !name || !*name) return 0;
    if (!session->skeletonData->findAnimation(spine::String(name))) return 0;
    if (!std::isfinite(mix_duration)) mix_duration = 0.5f;
    if (!std::isfinite(time_scale)) time_scale = 1.0f;
    if (mix_duration > 0.0f && !session->state->getCurrent(1)) {
        session->state->setEmptyAnimation(1, 0.0f);
        session->state->apply(*session->skeleton);
    }
    auto *entry = session->state->setAnimation(1, spine::String(name), loop != 0);
    entry->setMixDuration(std::fmax(0.0f, std::fmin(60.0f, mix_duration)));
    entry->setTimeScale(std::fmax(0.0f, std::fmin(100.0f, time_scale)));
    return 1;
}

extern "C" void airi_spine_set_empty_animation(airi_spine_session *session, size_t track, float mix_duration) {
    if (!session || !session->state) return;
    session->state->setEmptyAnimation(track, mix_duration);
}

extern "C" void airi_spine_set_default_mix(airi_spine_session *session, float seconds) {
    if (!session || !session->stateData) return;
    session->stateData->setDefaultMix(seconds);
}

extern "C" void airi_spine_set_lip_sync(airi_spine_session *session, float weight) {
    if (!session) return;
    if (std::isnan(weight)) weight = 0.0f;
    if (weight < 0.0f) weight = 0.0f;
    if (weight > 1.0f) weight = 1.0f;
    session->lipSync = weight;
}

extern "C" void airi_spine_set_mouth_slot(airi_spine_session *session, const char *name) {
    if (!session) return;
    session->mouthSlotName = name ? name : "";
}

extern "C" float airi_spine_get_lip_sync(airi_spine_session *session) {
    return session ? session->lipSync : 0.0f;
}

extern "C" void airi_spine_update(airi_spine_session *session, float delta_seconds) {
    if (!session || !session->state || !session->skeleton) return;
    if (!std::isfinite(delta_seconds)) delta_seconds = 0.0f;
    session->state->update(delta_seconds * session->animationSpeed);
    session->state->apply(*session->skeleton);
#if defined(AIRI_SPINE_42)
    session->skeleton->updateWorldTransform(spine::Physics_Update);
#else
    session->skeleton->updateWorldTransform();
#endif
}

extern "C" size_t airi_spine_page_count(airi_spine_session *session) {
    if (!session || !session->atlas) return 0;
    return session->atlas->getPages().size();
}

extern "C" const char *airi_spine_page_image(airi_spine_session *session, size_t index) {
    if (!session || !session->atlas) return "";
    auto &pages = session->atlas->getPages();
    if (index >= pages.size()) return "";
    return pages[index]->texturePath.buffer();
}

extern "C" int32_t airi_spine_page_pma(airi_spine_session *session, size_t index) {
    if (!session || !session->atlas) return 0;
    auto &pages = session->atlas->getPages();
    if (index >= pages.size()) return 0;
    return pages[index]->pma ? 1 : 0;
}
extern "C" void airi_spine_page_size(airi_spine_session *session, size_t index, uint32_t *out_width, uint32_t *out_height) {
    if (out_width) *out_width = 0;
    if (out_height) *out_height = 0;
    if (!session || !session->atlas) return;
    auto &pages = session->atlas->getPages();
    if (index >= pages.size()) return;
    if (out_width) *out_width = (uint32_t) pages[index]->width;
    if (out_height) *out_height = (uint32_t) pages[index]->height;
}

const SpineFrame &collectSpineFrame(airi_spine_session *session) {
    static const SpineFrame empty;
    if (!session) return empty;
    buildSessionDraws(session, &session->frame);
    return session->frame;
}

extern "C" void airi_spine_draw_counts(airi_spine_session *session,
                                        size_t *out_vertices,
                                        size_t *out_indices,
                                        size_t *out_draws) {
    const auto &draws = collectSpineFrame(session);
    if (out_vertices) *out_vertices = draws.vertices.size();
    if (out_indices) *out_indices = draws.indices.size();
    if (out_draws) *out_draws = draws.draws.size();
}

extern "C" int32_t airi_spine_collect_draws(airi_spine_session *session,
                                             airi_spine_vertex *out_vertices, size_t vertex_cap,
                                             uint16_t *out_indices, size_t index_cap,
                                             airi_spine_draw *out_draws, size_t draw_cap) {
    const auto &draws = collectSpineFrame(session);
    if (draws.vertices.size() > vertex_cap || draws.indices.size() > index_cap || draws.draws.size() > draw_cap) {
        return 0;
    }
    // Only the original Spine-specific ABI uses 2D vertices and u16 indices.
    for (size_t i = 0; i < draws.vertices.size(); ++i) {
        const auto &v = draws.vertices[i];
        out_vertices[i] = {v.x, v.y, v.u, v.v};
    }
    for (size_t i = 0; i < draws.indices.size(); ++i) {
        out_indices[i] = static_cast<uint16_t>(draws.indices[i]);
    }
    for (size_t i = 0; i < draws.draws.size(); ++i) {
        const auto &d = draws.draws[i];
        out_draws[i] = {static_cast<int32_t>(d.page), d.blend, d.alpha,
                        d.vertex_offset, d.vertex_count, d.index_offset, d.index_count};
    }
    return 1;
}

