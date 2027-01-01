/* WebP textures for the no_std Rust game, decoded with devkitPro's libwebp.
 * Linked only when the package holds WebP textures. */
#include <stddef.h>
#include <stdint.h>
#include <webp/decode.h>

/* Returns 0 after writing width * height RGBA8 pixels to out. */
int32_t engine_webp_decode(const uint8_t *data, size_t size, uint8_t *out,
                           uint32_t width, uint32_t height) {
    WebPBitstreamFeatures features;
    if (WebPGetFeatures(data, size, &features) != VP8_STATUS_OK || features.has_animation
        || features.width != (int)width || features.height != (int)height)
        return -1;
    size_t stride = (size_t)width * 4;
    return WebPDecodeRGBAInto(data, size, out, stride * height, (int)stride) ? 0 : -1;
}
