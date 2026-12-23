// Mac package comparisons in an explicit sRGB working space.
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { WIDTH = 1280, HEIGHT = 720 };

static uint8_t *decode(const char *path, size_t width, size_t height) {
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, strlen(path), false);
    CGImageSourceRef source = CGImageSourceCreateWithURL(url, NULL);
    CFRelease(url);
    if (!source) return NULL;
    CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
    CFRelease(source);
    if (!image) return NULL;
    if (CGImageGetWidth(image) != width || CGImageGetHeight(image) != height) {
        CGImageRelease(image);
        return NULL;
    }
    uint8_t *out = calloc(width * height, 4);
    if (out) {
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef context = CGBitmapContextCreate(out, width, height, 8, width * 4, space,
                                                      kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (context) {
            CGContextDrawImage(context, CGRectMake(0, 0, width, height), image);
            CGContextRelease(context);
        } else {
            free(out);
            out = NULL;
        }
    }
    CGImageRelease(image);
    return out;
}

// Model previews use the same camera and resolution in software and Metal.
// Report edge disagreements separately from the error across the whole frame.
static int compare_model(const char *reference, const char *native) {
    const unsigned pixels = 960 * 720;
    uint8_t *cpu = decode(reference, 960, 720);
    uint8_t *gpu = decode(native, 960, 720);
    if (!cpu || !gpu) {
        free(cpu);
        free(gpu);
        return 3;
    }
    uint32_t distribution[256] = {0}, difference = 0, large = 0;
    for (unsigned i = 0; i < pixels; ++i) {
        unsigned worst = 0;
        for (unsigned c = 0; c < 3; ++c) {
            unsigned d = (unsigned)abs(cpu[4*i+c] - gpu[4*i+c]);
            difference += d;
            if (d > worst) worst = d;
        }
        ++distribution[worst];
        if (worst > 8) ++large;
    }
    free(cpu);
    free(gpu);
    unsigned p99 = 0, sum = distribution[0];
    while (p99 < 255 && sum < pixels * 99 / 100) sum += distribution[++p99];
    printf("{\"mae_8bit\":%.6f,\"p99_max_rgb\":%u,\"pixels_above_8\":%u}\n",
           difference / (3.0 * pixels), p99, large);
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 4 && !strcmp(argv[1], "--model")) return compare_model(argv[2], argv[3]);
    if (argc != 5) return 2;
    uint8_t *full = decode(argv[1], WIDTH, HEIGHT);
    uint8_t *lean = decode(argv[2], WIDTH, HEIGHT);
    uint8_t *gpu = decode(argv[3], WIDTH, HEIGHT);
    uint8_t *cpu = decode(argv[4], WIDTH/2, HEIGHT/2);
    if (!full || !lean || !cpu || !gpu) return 3;
    unsigned changed = 0, footer = 0, highlights = 0;
    double difference = 0.0;
    for (unsigned y = 0; y < HEIGHT; ++y) {
        for (unsigned x = 0; x < WIDTH; ++x) {
            unsigned pos = (y * WIDTH + x) * 4;
            if (memcmp(full+pos, lean+pos, 4)) {
                // Only the "TAB / 3D VIEW" hint is intentionally absent.
                if (y >= 684 && y < 704 && x >= 536 && x < 748) ++footer;
                else ++changed;
            }
            if ((x | y) & 1) continue;
            for (unsigned c = 0; c < 3; ++c) {
                const uint8_t *v = gpu + pos + c;
                double box = (v[0]+v[4]+v[WIDTH*4]+v[WIDTH*4+4]) * 0.25;
                double reference = cpu[((y/2)*(WIDTH/2) + x/2)*4 + c];
                difference += fabs(box - reference);
                if (box > 160) ++highlights;
            }
        }
    }
    free(full);
    free(lean);
    free(gpu);
    free(cpu);
    double mae = difference / ((WIDTH/2)*(HEIGHT/2)*3);
    printf("{\"changed_2d_pixels\":%u,\"footer_pixels\":%u,\"scene_mae_8bit\":%.5f,\"highlights\":%u}\n",
           changed, footer, mae, highlights);
    return changed == 0 && footer > 0 && mae < 6.0 && highlights > 1500 ? 0 : 1;
}
