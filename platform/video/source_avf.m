// AVFoundation decoder, used by the macOS host.
#import <AVFoundation/AVFoundation.h>
#include "source.h"
#include "engine_host.h"
#include <stdlib.h>

@interface EngineVideoReader : NSObject
@property(nonatomic, strong) AVURLAsset *asset;
@property(nonatomic, strong) AVAssetTrack *track;
@property(nonatomic, strong) AVAssetReader *reader;
@property(nonatomic, strong) AVAssetReaderTrackOutput *output;
@property(nonatomic) uint32_t width;
@property(nonatomic) uint32_t height;
@end
@implementation EngineVideoReader
- (BOOL)startAt:(uint64_t)time {
    [self.reader cancelReading];
    NSError *error = nil;
    AVAssetReader *reader = [AVAssetReader assetReaderWithAsset:self.asset error:&error];
    if (!reader) return NO;
    NSDictionary *settings = @{
        (id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA),
        (id)kCVPixelBufferWidthKey: @(self.width),
        (id)kCVPixelBufferHeightKey: @(self.height),
    };
    AVAssetReaderTrackOutput *output =
        [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:self.track
                                                   outputSettings:settings];
    output.alwaysCopiesSampleData = NO;
    if (![reader canAddOutput:output]) return NO;
    [reader addOutput:output];
    reader.timeRange = CMTimeRangeMake(CMTimeMake((int64_t)time, 1000000000), kCMTimePositiveInfinity);
    if (![reader startReading]) return NO;
    self.reader = reader;
    self.output = output;
    return YES;
}
@end

VideoSource *video_source_open(const char *path, uint32_t width, uint32_t height,
                               uint64_t *duration_ns) {
    @autoreleasepool {
        NSString *file = [NSString stringWithUTF8String:path];
        if (!file) return NULL;
        EngineVideoReader *source = [EngineVideoReader new];
        source.asset = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithPath:file] options:nil];
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        source.track = [source.asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        CMTime duration = source.asset.duration;
#pragma clang diagnostic pop
        if (!source.track) return NULL;
        source.width = width;
        source.height = height;
        if (![source startAt:0]) return NULL;
        double seconds = CMTimeGetSeconds(duration);
        *duration_ns = seconds > 0 ? (uint64_t)(seconds * 1e9) : 0;
        return (VideoSource *)CFBridgingRetain(source);
    }
}

int video_source_next(VideoSource *handle, uint8_t *rgba, uint64_t *time_ns) {
    @autoreleasepool {
        EngineVideoReader *source = (__bridge EngineVideoReader *)handle;
        CMSampleBufferRef sample = [source.output copyNextSampleBuffer];
        if (!sample) return source.reader.status == AVAssetReaderStatusCompleted ? 0 : -1;
        CVImageBufferRef image = CMSampleBufferGetImageBuffer(sample);
        if (!image || CVPixelBufferGetWidth(image) != source.width ||
            CVPixelBufferGetHeight(image) != source.height ||
            CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
            CFRelease(sample);
            return -1;
        }
        const uint8_t *base = CVPixelBufferGetBaseAddress(image);
        size_t pitch = CVPixelBufferGetBytesPerRow(image);
        for (uint32_t y = 0; y < source.height; ++y) {
            const uint8_t *in = base + y * pitch;
            uint8_t *out = rgba + (size_t)y * source.width * 4;
            for (uint32_t x = 0; x < source.width; ++x, in += 4, out += 4) {
                out[0] = in[2];
                out[1] = in[1];
                out[2] = in[0];
                out[3] = 255;
            }
        }
        CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
        double seconds = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample));
        *time_ns = seconds > 0 ? (uint64_t)(seconds * 1e9) : 0;
        CFRelease(sample);
        return 1;
    }
}

int video_source_seek(VideoSource *handle, uint64_t time_ns) {
    @autoreleasepool {
        return [(__bridge EngineVideoReader *)handle startAt:time_ns] ? 0 : -1;
    }
}

uint32_t video_source_decoder(const VideoSource *handle) {
    (void)handle;
    return ENGINE_VIDEO_SYSTEM;
}

void video_source_close(VideoSource *handle) {
    @autoreleasepool {
        EngineVideoReader *source = CFBridgingRelease(handle);
        [source.reader cancelReading];
    }
}
