#import <Accelerate/Accelerate.h>
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <objc/runtime.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static void write_err(char *buf, size_t cap, NSString *msg) {
    if (!buf || cap == 0) {
        return;
    }
    const char *utf8 = msg ? [msg UTF8String] : "unknown error";
    if (!utf8) {
        utf8 = "unknown error";
    }
    size_t len = strlen(utf8);
    if (len >= cap) {
        len = cap - 1;
    }
    memcpy(buf, utf8, len);
    buf[len] = '\0';
}

static int cgimage_to_rgba(CGImageRef image, uint8_t **out_rgba, size_t *out_len, uint32_t *out_w, uint32_t *out_h, char *out_err, size_t err_cap) {
    size_t w = CGImageGetWidth(image);
    size_t h = CGImageGetHeight(image);
    if (w == 0 || h == 0) {
        write_err(out_err, err_cap, @"CGImage has zero dimensions");
        return -1;
    }
    size_t total = w * h * 4;
    uint8_t *rgba = (uint8_t *)malloc(total);
    if (!rgba) {
        write_err(out_err, err_cap, @"out of memory allocating RGBA buffer");
        return -1;
    }

    size_t bpp = CGImageGetBitsPerPixel(image);
    size_t bpc = CGImageGetBitsPerComponent(image);
    CGBitmapInfo info = CGImageGetBitmapInfo(image);
    uint32_t order = info & kCGBitmapByteOrderMask;
    CGImageAlphaInfo alpha = info & kCGBitmapAlphaInfoMask;

    // Fast path: 32-bit BGRA (kCGBitmapByteOrder32Little + First/NoneSkipFirst)
    if (bpp == 32 && bpc == 8 && order == kCGBitmapByteOrder32Little &&
        (alpha == kCGImageAlphaPremultipliedFirst || alpha == kCGImageAlphaFirst || alpha == kCGImageAlphaNoneSkipFirst)) {
        CGDataProviderRef provider = CGImageGetDataProvider(image);
        CFDataRef data = provider ? CGDataProviderCopyData(provider) : NULL;
        if (data) {
            const uint8_t *src = CFDataGetBytePtr(data);
            size_t src_len = (size_t)CFDataGetLength(data);
            size_t stride = CGImageGetBytesPerRow(image);
            if (src && stride >= w * 4 && src_len >= (h - 1) * stride + w * 4) {
                vImage_Buffer srcBuf = { (void *)src, (vImagePixelCount)h, (vImagePixelCount)w, stride };
                vImage_Buffer dstBuf = { rgba, (vImagePixelCount)h, (vImagePixelCount)w, w * 4 };
                const uint8_t map[4] = { 2, 1, 0, 3 };
                if (vImagePermuteChannels_ARGB8888(&srcBuf, &dstBuf, map, kvImageNoFlags) == kvImageNoError) {
                    uint8_t opaque = 255;
                    vImageOverwriteChannelsWithScalar_ARGB8888(opaque, &dstBuf, &dstBuf, 0x1, kvImageNoFlags);
                } else {
                    for (size_t y = 0; y < h; y++) {
                        const uint8_t *srow = src + y * stride;
                        uint8_t *drow = rgba + y * (w * 4);
                        for (size_t x = 0; x < w; x++) {
                            drow[x * 4 + 0] = srow[x * 4 + 2];
                            drow[x * 4 + 1] = srow[x * 4 + 1];
                            drow[x * 4 + 2] = srow[x * 4 + 0];
                            drow[x * 4 + 3] = 255;
                        }
                    }
                }
                CFRelease(data);
                *out_rgba = rgba;
                *out_len = total;
                *out_w = (uint32_t)w;
                *out_h = (uint32_t)h;
                return 0;
            }
            CFRelease(data);
        }
    }

    // Fallback: draw into 32-bit RGBA bitmap context in original or sRGB space
    CGColorSpaceRef cs = CGImageGetColorSpace(image);
    CGColorSpaceRef owned_cs = NULL;
    if (!cs) {
        owned_cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        cs = owned_cs;
    }
    CGContextRef ctx = CGBitmapContextCreate(
        rgba, w, h, 8, w * 4, cs,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
    );
    if (owned_cs) {
        CGColorSpaceRelease(owned_cs);
    }
    if (!ctx) {
        free(rgba);
        write_err(out_err, err_cap, @"CGBitmapContextCreate failed");
        return -1;
    }
    CGContextDrawImage(ctx, CGRectMake(0, 0, (CGFloat)w, (CGFloat)h), image);
    CGContextRelease(ctx);
    for (size_t i = 0; i < total; i += 4) {
        rgba[i + 3] = 255;
    }
    *out_rgba = rgba;
    *out_len = total;
    *out_w = (uint32_t)w;
    *out_h = (uint32_t)h;
    return 0;
}

static int pixelbuffer_to_rgba(CVImageBufferRef pb, uint8_t **out_rgba, size_t *out_len, uint32_t *out_w, uint32_t *out_h, char *out_err, size_t err_cap) {
    if (CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        write_err(out_err, err_cap, @"CVPixelBufferLockBaseAddress failed");
        return -1;
    }
    size_t w = CVPixelBufferGetWidth(pb);
    size_t h = CVPixelBufferGetHeight(pb);
    size_t stride = CVPixelBufferGetBytesPerRow(pb);
    const uint8_t *src = (const uint8_t *)CVPixelBufferGetBaseAddress(pb);
    if (!src || w == 0 || h == 0 || stride < w * 4) {
        CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
        write_err(out_err, err_cap, @"invalid CVPixelBuffer layout");
        return -1;
    }
    size_t total = w * h * 4;
    uint8_t *rgba = (uint8_t *)malloc(total);
    if (!rgba) {
        CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
        write_err(out_err, err_cap, @"out of memory allocating RGBA buffer");
        return -1;
    }
    vImage_Buffer srcBuf = { (void *)src, (vImagePixelCount)h, (vImagePixelCount)w, stride };
    vImage_Buffer dstBuf = { rgba, (vImagePixelCount)h, (vImagePixelCount)w, w * 4 };
    const uint8_t map[4] = { 2, 1, 0, 3 };
    if (vImagePermuteChannels_ARGB8888(&srcBuf, &dstBuf, map, kvImageNoFlags) == kvImageNoError) {
        uint8_t opaque = 255;
        vImageOverwriteChannelsWithScalar_ARGB8888(opaque, &dstBuf, &dstBuf, 0x1, kvImageNoFlags);
    } else {
        for (size_t y = 0; y < h; y++) {
            const uint8_t *srow = src + y * stride;
            uint8_t *drow = rgba + y * (w * 4);
            for (size_t x = 0; x < w; x++) {
                drow[x * 4 + 0] = srow[x * 4 + 2];
                drow[x * 4 + 1] = srow[x * 4 + 1];
                drow[x * 4 + 2] = srow[x * 4 + 0];
                drow[x * 4 + 3] = 255;
            }
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
    *out_rgba = rgba;
    *out_len = total;
    *out_w = (uint32_t)w;
    *out_h = (uint32_t)h;
    return 0;
}

API_AVAILABLE(macos(12.3))
@interface ShotmarkStreamOutput : NSObject <SCStreamOutput>
@property (nonatomic, strong) dispatch_semaphore_t sem;
@property (nonatomic, assign) BOOL captured;
@property (nonatomic, assign) uint8_t *rgba;
@property (nonatomic, assign) size_t len;
@property (nonatomic, assign) uint32_t width;
@property (nonatomic, assign) uint32_t height;
@property (nonatomic, assign) int32_t status;
@property (nonatomic, copy) NSString *errorMessage;
@end

@implementation ShotmarkStreamOutput
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen || self.captured) {
        return;
    }
    if (!CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    CVImageBufferRef pb = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!pb) {
        return;
    }
    self.captured = YES;
    char err[256] = {0};
    uint8_t *buf = NULL;
    size_t len = 0;
    uint32_t w = 0, h = 0;
    if (pixelbuffer_to_rgba(pb, &buf, &len, &w, &h, err, sizeof(err)) == 0) {
        self.rgba = buf;
        self.len = len;
        self.width = w;
        self.height = h;
        self.status = 0;
    } else {
        self.status = -1;
        self.errorMessage = [NSString stringWithUTF8String:err];
    }
    dispatch_semaphore_signal(self.sem);
}
@end

/// Returns:
///   0 on success (*out_backend = 1 for SCScreenshotManager, 2 for SCStream)
///   1 when ScreenCaptureKit is unavailable on this OS (caller should fall back to screencapture)
///   2 when an excluded window ID was requested but not found on screen (caller should hide & retry)
///  -1 on capture failure
int32_t shotmark_macos_capture_display(
    uint32_t display_id,
    const uint32_t *excluded_window_ids,
    size_t excluded_count,
    uint8_t **out_rgba,
    size_t *out_len,
    uint32_t *out_width,
    uint32_t *out_height,
    uint8_t *out_backend,
    char *out_err,
    size_t err_cap
) {
    @autoreleasepool {
        if (out_backend) *out_backend = 0;
        if (@available(macOS 12.3, *)) {
            if (NSClassFromString(@"SCShareableContent") == nil) {
                write_err(out_err, err_cap, @"ScreenCaptureKit unavailable");
                return 1;
            }
            __block SCShareableContent *content = nil;
            __block NSError *contentErr = nil;
            dispatch_semaphore_t contentSem = dispatch_semaphore_create(0);
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                        onScreenWindowsOnly:YES
                                                          completionHandler:^(SCShareableContent * _Nullable sc, NSError * _Nullable err) {
                content = sc;
                contentErr = err;
                dispatch_semaphore_signal(contentSem);
            }];
            if (dispatch_semaphore_wait(contentSem, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) != 0) {
                write_err(out_err, err_cap, @"SCShareableContent timed out");
                return -1;
            }
            if (!content || contentErr) {
                write_err(out_err, err_cap, contentErr ? contentErr.localizedDescription : @"SCShareableContent returned nil");
                return -1;
            }

            SCDisplay *targetDisplay = nil;
            for (SCDisplay *d in content.displays) {
                if (d.displayID == display_id) {
                    targetDisplay = d;
                    break;
                }
            }
            if (!targetDisplay) {
                write_err(out_err, err_cap, @"matching SCDisplay not found");
                return -1;
            }

            NSMutableArray<SCWindow *> *excluded = [NSMutableArray array];
            size_t matched_count = 0;
            if (excluded_window_ids && excluded_count > 0) {
                for (size_t i = 0; i < excluded_count; i++) {
                    uint32_t targetId = excluded_window_ids[i];
                    BOOL found = NO;
                    for (SCWindow *win in content.windows) {
                        if (win.windowID == targetId) {
                            [excluded addObject:win];
                            found = YES;
                            break;
                        }
                    }
                    if (found) {
                        matched_count++;
                    }
                }
                if (matched_count < excluded_count) {
                    write_err(out_err, err_cap, @"excluded window id not found in SCShareableContent");
                    return 2;
                }
            }

            SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:targetDisplay excludingWindows:excluded];
            SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
            size_t pxW = targetDisplay.width;
            size_t pxH = targetDisplay.height;
            CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display_id);
            if (mode) {
                size_t mw = CGDisplayModeGetPixelWidth(mode);
                size_t mh = CGDisplayModeGetPixelHeight(mode);
                if (mw > 0 && mh > 0) {
                    pxW = mw;
                    pxH = mh;
                }
                CGDisplayModeRelease(mode);
            }
            config.width = pxW;
            config.height = pxH;
            config.showsCursor = NO;
            config.pixelFormat = kCVPixelFormatType_32BGRA;

            if (@available(macOS 14.0, *)) {
                if (NSClassFromString(@"SCScreenshotManager") != nil) {
                    __block CMSampleBufferRef capturedSB = NULL;
                    __block NSError *sbErr = nil;
                    dispatch_semaphore_t sbSem = dispatch_semaphore_create(0);
                    [SCScreenshotManager captureSampleBufferWithFilter:filter
                                                         configuration:config
                                                     completionHandler:^(CMSampleBufferRef _Nullable sampleBuffer, NSError * _Nullable error) {
                        if (sampleBuffer && CMSampleBufferIsValid(sampleBuffer)) {
                            capturedSB = (CMSampleBufferRef)CFRetain(sampleBuffer);
                        }
                        sbErr = error;
                        dispatch_semaphore_signal(sbSem);
                    }];
                    if (dispatch_semaphore_wait(sbSem, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) != 0) {
                        write_err(out_err, err_cap, @"SCScreenshotManager timed out");
                        return -1;
                    }
                    if (capturedSB && !sbErr) {
                        CVImageBufferRef pb = CMSampleBufferGetImageBuffer(capturedSB);
                        if (pb) {
                            int rc = pixelbuffer_to_rgba(pb, out_rgba, out_len, out_width, out_height, out_err, err_cap);
                            CFRelease(capturedSB);
                            if (rc == 0 && out_backend) {
                                *out_backend = 1;
                            }
                            return rc;
                        }
                        CFRelease(capturedSB);
                    } else if (capturedSB) {
                        CFRelease(capturedSB);
                    }

                    // Fallback to captureImageWithFilter if sample buffer had no image buffer
                    __block CGImageRef capturedImage = NULL;
                    __block NSError *capErr = nil;
                    dispatch_semaphore_t capSem = dispatch_semaphore_create(0);
                    [SCScreenshotManager captureImageWithFilter:filter
                                                  configuration:config
                                              completionHandler:^(CGImageRef _Nullable image, NSError * _Nullable error) {
                        if (image) {
                            capturedImage = CGImageRetain(image);
                        }
                        capErr = error;
                        dispatch_semaphore_signal(capSem);
                    }];
                    if (dispatch_semaphore_wait(capSem, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) != 0) {
                        write_err(out_err, err_cap, @"SCScreenshotManager timed out");
                        return -1;
                    }
                    if (!capturedImage || capErr) {
                        if (capturedImage) CGImageRelease(capturedImage);
                        write_err(out_err, err_cap, capErr ? capErr.localizedDescription : (sbErr ? sbErr.localizedDescription : @"SCScreenshotManager returned nil"));
                        return -1;
                    }
                    int rc = cgimage_to_rgba(capturedImage, out_rgba, out_len, out_width, out_height, out_err, err_cap);
                    CGImageRelease(capturedImage);
                    if (rc == 0 && out_backend) {
                        *out_backend = 1;
                    }
                    return rc;
                }
            }

            // macOS 13 (and 12.3+) SCStream single-frame fallback
            config.minimumFrameInterval = CMTimeMake(1, 60);
            config.queueDepth = 2;
            ShotmarkStreamOutput *output = [[ShotmarkStreamOutput alloc] init];
            output.sem = dispatch_semaphore_create(0);
            output.status = -1;

            SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:nil];
            dispatch_queue_t q = dispatch_queue_create("app.piwinwin.shotmark.sck", DISPATCH_QUEUE_SERIAL);
            NSError *addErr = nil;
            if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen sampleHandlerQueue:q error:&addErr]) {
                write_err(out_err, err_cap, addErr ? addErr.localizedDescription : @"addStreamOutput failed");
                return -1;
            }
            __block NSError *startErr = nil;
            dispatch_semaphore_t startSem = dispatch_semaphore_create(0);
            [stream startCaptureWithCompletionHandler:^(NSError * _Nullable error) {
                startErr = error;
                dispatch_semaphore_signal(startSem);
            }];
            if (dispatch_semaphore_wait(startSem, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) != 0 || startErr) {
                write_err(out_err, err_cap, startErr ? startErr.localizedDescription : @"SCStream startCapture failed");
                return -1;
            }
            long waitRes = dispatch_semaphore_wait(output.sem, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC));
            dispatch_semaphore_t stopSem = dispatch_semaphore_create(0);
            [stream stopCaptureWithCompletionHandler:^(NSError * _Nullable error) {
                (void)error;
                dispatch_semaphore_signal(stopSem);
            }];
            dispatch_semaphore_wait(stopSem, dispatch_time(DISPATCH_TIME_NOW, 1 * NSEC_PER_SEC));

            if (waitRes != 0 || output.status != 0 || !output.rgba) {
                if (output.rgba) free(output.rgba);
                write_err(out_err, err_cap, output.errorMessage ?: @"SCStream timed out before first frame");
                return -1;
            }
            *out_rgba = output.rgba;
            *out_len = output.len;
            *out_width = output.width;
            *out_height = output.height;
            if (out_backend) *out_backend = 2;
            return 0;
        }
        write_err(out_err, err_cap, @"macOS < 12.3");
        return 1;
    }
}

void shotmark_macos_free_buffer(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

uint32_t shotmark_macos_window_number(void *ns_view_ptr) {
    if (!ns_view_ptr) {
        return 0;
    }
    NSView *view = (__bridge NSView *)ns_view_ptr;
    NSWindow *win = [view window];
    if (!win) {
        return 0;
    }
    NSInteger num = [win windowNumber];
    return num > 0 ? (uint32_t)num : 0;
}

static BOOL shotmark_accepts_first_mouse(id self, SEL _cmd, NSEvent *event) {
    (void)self;
    (void)_cmd;
    (void)event;
    return YES;
}

void shotmark_macos_enable_first_mouse(void *ns_view_ptr) {
    if (!ns_view_ptr) {
        return;
    }
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSView *view = (__bridge NSView *)ns_view_ptr;
        Class cls = [view class];
        if (cls) {
            class_replaceMethod(
                cls,
                @selector(acceptsFirstMouse:),
                (IMP)shotmark_accepts_first_mouse,
                "B@:@"
            );
        }
    });
}
