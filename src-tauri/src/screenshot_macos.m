#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <dispatch/dispatch.h>
#import <math.h>
#import <stdio.h>
#import <stdlib.h>
#import <string.h>
#import <unistd.h>

typedef void (*ImScreenSourceCallback)(
    int kind,
    const char *source_id,
    const char *name,
    const char *detail,
    int width,
    int height,
    int is_default,
    void *context
);

static void copy_error(char *buffer, size_t length, NSString *message) {
    if (buffer == NULL || length == 0) {
        return;
    }
    const char *utf8 = message != nil ? message.UTF8String : "Screen capture failed.";
    if (utf8 == NULL) {
        utf8 = "Screen capture failed.";
    }
    strncpy(buffer, utf8, length - 1);
    buffer[length - 1] = '\0';
}

int im_macos_screen_supported(void) {
    if (@available(macOS 14.0, *)) {
        return 1;
    }
    return 0;
}

static SCShareableContent *im_get_shareable_content(BOOL *out_timed_out) {
    __block SCShareableContent *content_result = nil;
    dispatch_semaphore_t semaphore = dispatch_semaphore_create(0);
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:YES
        onScreenWindowsOnly:YES
        completionHandler:^(SCShareableContent *_Nullable content, NSError *_Nullable error) {
            (void)error;
            content_result = content;
            dispatch_semaphore_signal(semaphore);
        }];
    long wait_result = dispatch_semaphore_wait(
        semaphore,
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)(10 * NSEC_PER_SEC))
    );
    if (wait_result != 0) {
        if (out_timed_out != NULL) {
            *out_timed_out = YES;
        }
        return nil;
    }
    return content_result;
}

static CGDirectDisplayID im_pointer_display_id(void) {
    NSPoint mouse = [NSEvent mouseLocation];
    CGRect primary_bounds = CGDisplayBounds(CGMainDisplayID());
    CGFloat primary_height = CGRectGetHeight(primary_bounds) + CGRectGetMinY(primary_bounds);
    CGPoint point = CGPointMake(mouse.x, primary_height - mouse.y);
    CGDirectDisplayID displays[8];
    uint32_t count = 0;
    CGError error = CGGetDisplaysWithPoint(point, 8, displays, &count);
    if (error == kCGErrorSuccess && count > 0) {
        return displays[0];
    }
    return kCGNullDirectDisplay;
}

int im_macos_list_screen_sources(
    ImScreenSourceCallback callback,
    void *context,
    char *error_buffer,
    size_t error_length
) {
    if (@available(macOS 14.0, *)) {
        // Supported below.
    } else {
        copy_error(error_buffer, error_length, @"Screen capture requires macOS 14.0 or later.");
        return 2;
    }
    if (!CGPreflightScreenCaptureAccess()) {
        if (!CGRequestScreenCaptureAccess()) {
            copy_error(
                error_buffer,
                error_length,
                @"Screen Recording permission is required. Allow Interview Monk in System Settings > Privacy & Security > Screen Recording, then retry (restart if macOS asks)."
            );
            return 1;
        }
    }
    BOOL timed_out = NO;
    SCShareableContent *content = im_get_shareable_content(&timed_out);
    if (content == nil) {
        if (timed_out) {
            copy_error(error_buffer, error_length, @"Timed out waiting for screen content.");
        } else {
            copy_error(
                error_buffer,
                error_length,
                @"Screen content is unavailable. Check Screen Recording permission and try again."
            );
        }
        return 3;
    }
    CGDirectDisplayID pointer_display = im_pointer_display_id();
    CGDirectDisplayID primary_display = CGMainDisplayID();
    NSArray<SCDisplay *> *displays = content.displays;
    CGDirectDisplayID default_display = kCGNullDirectDisplay;
    for (SCDisplay *display in displays) {
        if (display.displayID == pointer_display) {
            default_display = display.displayID;
            break;
        }
    }
    if (default_display == kCGNullDirectDisplay) {
        for (SCDisplay *display in displays) {
            if (display.displayID == primary_display) {
                default_display = display.displayID;
                break;
            }
        }
    }
    if (default_display == kCGNullDirectDisplay && displays.count > 0) {
        default_display = displays.firstObject.displayID;
    }
    for (SCDisplay *display in displays) {
        char source_id[64];
        snprintf(source_id, sizeof(source_id), "display:%u", (unsigned int)display.displayID);
        NSString *name = display.displayID == primary_display
            ? @"Main display"
            : [NSString stringWithFormat:@"Display %u", (unsigned int)display.displayID];
        NSString *detail = [NSString stringWithFormat:@"%ldx%ld%@",
                            (long)display.width,
                            (long)display.height,
                            display.displayID == default_display ? @" · under pointer" : @""];
        if (callback != NULL) {
            callback(
                0,
                source_id,
                name.UTF8String,
                detail.UTF8String,
                (int)display.width,
                (int)display.height,
                display.displayID == default_display ? 1 : 0,
                context
            );
        }
    }
    pid_t own_pid = getpid();
    NSArray<SCWindow *> *windows = content.windows;
    int emitted_windows = 0;
    for (SCWindow *window in windows) {
        if (emitted_windows >= 200) {
            break;
        }
        if (window.owningApplication == nil || window.owningApplication.processID == own_pid) {
            continue;
        }
        if (![window isOnScreen]) {
            continue;
        }
        NSString *title = window.title;
        if (title == nil || title.length == 0) {
            continue;
        }
        CGRect frame = window.frame;
        int width = (int)llround(CGRectGetWidth(frame));
        int height = (int)llround(CGRectGetHeight(frame));
        if (width <= 0 || height <= 0) {
            continue;
        }
        char source_id[64];
        snprintf(source_id, sizeof(source_id), "window:%u", (unsigned int)window.windowID);
        NSString *app_name = window.owningApplication.applicationName ?: @"";
        NSString *detail = [NSString stringWithFormat:@"%@ · %dx%d", app_name, width, height];
        if (callback != NULL) {
            callback(
                1,
                source_id,
                title.UTF8String,
                detail.UTF8String,
                width,
                height,
                0,
                context
            );
        }
        emitted_windows += 1;
    }
    return 0;
}

int im_macos_top_window(
    char *out_source_id,
    size_t source_id_len,
    char *out_name,
    size_t name_len,
    char *error_buffer,
    size_t error_length
) {
    if (out_source_id == NULL || source_id_len == 0 || out_name == NULL || name_len == 0) {
        copy_error(error_buffer, error_length, @"Invalid top-window capture request.");
        return 4;
    }
    out_source_id[0] = '\0';
    out_name[0] = '\0';
    CFArrayRef raw_windows = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID
    );
    if (raw_windows == NULL) {
        copy_error(error_buffer, error_length, @"The on-screen window list could not be read.");
        return 3;
    }
    NSArray *windows = (__bridge_transfer NSArray *)raw_windows;
    pid_t own_pid = getpid();
    for (NSDictionary *info in windows) {
        if (![info isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        pid_t owner_pid = [info[(id)kCGWindowOwnerPID] intValue];
        NSInteger layer = [info[(id)kCGWindowLayer] integerValue];
        double alpha = [info[(id)kCGWindowAlpha] doubleValue];
        if (owner_pid == own_pid || layer != 0 || alpha <= 0.01) {
            continue;
        }
        CGRect bounds = CGRectZero;
        NSDictionary *bounds_dict = info[(id)kCGWindowBounds];
        if (![bounds_dict isKindOfClass:[NSDictionary class]]
            || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds_dict, &bounds)) {
            continue;
        }
        if (CGRectGetWidth(bounds) < 40.0 || CGRectGetHeight(bounds) < 40.0) {
            continue;
        }
        unsigned int window_number = [info[(id)kCGWindowNumber] unsignedIntValue];
        if (window_number == 0) {
            continue;
        }
        NSString *title = info[(id)kCGWindowName];
        NSString *owner_name = info[(id)kCGWindowOwnerName];
        NSString *name = title.length > 0 ? title : owner_name;
        if (name == nil || name.length == 0) {
            name = @"Window";
        }
        snprintf(out_source_id, source_id_len, "window:%u", window_number);
        copy_error(out_name, name_len, name);
        return 0;
    }
    copy_error(error_buffer, error_length, @"No other visible window is available to capture.");
    return 3;
}

int im_macos_capture_source(
    const char *source_id,
    int *out_width,
    int *out_height,
    unsigned char **out_data,
    char *error_buffer,
    size_t error_length
) {
    if (out_width == NULL || out_height == NULL || out_data == NULL) {
        copy_error(error_buffer, error_length, @"Invalid screen capture request.");
        return 4;
    }
    *out_width = 0;
    *out_height = 0;
    *out_data = NULL;
    if (@available(macOS 14.0, *)) {
        // Supported below.
    } else {
        copy_error(error_buffer, error_length, @"Screen capture requires macOS 14.0 or later.");
        return 2;
    }
    if (!CGPreflightScreenCaptureAccess()) {
        if (!CGRequestScreenCaptureAccess()) {
            copy_error(
                error_buffer,
                error_length,
                @"Screen Recording permission is required. Allow Interview Monk in System Settings > Privacy & Security > Screen Recording, then retry (restart if macOS asks)."
            );
            return 1;
        }
    }
    if (source_id == NULL) {
        copy_error(error_buffer, error_length, @"No screen source was selected.");
        return 3;
    }
    BOOL capture_display = strncmp(source_id, "display:", 8) == 0;
    BOOL capture_window = strncmp(source_id, "window:", 7) == 0;
    if (!capture_display && !capture_window) {
        copy_error(error_buffer, error_length, @"The selected screen source is not recognized.");
        return 3;
    }
    unsigned long identifier = strtoul(capture_display ? source_id + 8 : source_id + 7, NULL, 10);
    SCShareableContent *content = im_get_shareable_content(NULL);
    if (content == nil) {
        copy_error(
            error_buffer,
            error_length,
            @"The selected display or window is no longer available."
        );
        return 3;
    }
    SCContentFilter *filter = nil;
    if (capture_display) {
        SCDisplay *target = nil;
        for (SCDisplay *display in content.displays) {
            if (display.displayID == (CGDirectDisplayID)identifier) {
                target = display;
                break;
            }
        }
        if (target == nil) {
            copy_error(error_buffer, error_length, @"The selected display is no longer available.");
            return 3;
        }
        pid_t own_pid = getpid();
        NSMutableArray<SCWindow *> *excluded = [NSMutableArray array];
        for (SCWindow *window in content.windows) {
            if (window.owningApplication != nil && window.owningApplication.processID == own_pid) {
                [excluded addObject:window];
            }
        }
        filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excluded];
    } else {
        SCWindow *target = nil;
        pid_t own_pid = getpid();
        for (SCWindow *window in content.windows) {
            if ((CGWindowID)identifier != window.windowID) {
                continue;
            }
            if (window.owningApplication != nil && window.owningApplication.processID == own_pid) {
                copy_error(error_buffer, error_length, @"The assistant's own window cannot be captured.");
                return 3;
            }
            target = window;
            break;
        }
        if (target == nil) {
            copy_error(error_buffer, error_length, @"The selected window is no longer available.");
            return 3;
        }
        filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:target];
    }
    if (filter == nil) {
        copy_error(error_buffer, error_length, @"The selected screen source could not be filtered.");
        return 3;
    }
    CGRect content_rect = filter.contentRect;
    double scale = filter.pointPixelScale;
    double pixel_width = ceil(CGRectGetWidth(content_rect) * scale);
    double pixel_height = ceil(CGRectGetHeight(content_rect) * scale);
    if (!isfinite(pixel_width) || !isfinite(pixel_height)
        || pixel_width < 1.0 || pixel_height < 1.0
        || pixel_width > 16384.0 || pixel_height > 16384.0) {
        copy_error(error_buffer, error_length, @"The selected source returned an invalid frame size.");
        return 3;
    }
    SCStreamConfiguration *configuration = [[SCStreamConfiguration alloc] init];
    configuration.width = (size_t)pixel_width;
    configuration.height = (size_t)pixel_height;
    configuration.showsCursor = NO;
    configuration.capturesAudio = NO;

    __block CGImageRef captured_image = NULL;
    dispatch_semaphore_t semaphore = dispatch_semaphore_create(0);
    [SCScreenshotManager
        captureImageWithFilter:filter
                 configuration:configuration
             completionHandler:^(CGImageRef _Nullable image, NSError *_Nullable error) {
                 (void)error;
                 if (image != NULL) {
                     captured_image = CGImageRetain(image);
                 }
                 dispatch_semaphore_signal(semaphore);
             }];
    long wait_result = dispatch_semaphore_wait(
        semaphore,
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)(10 * NSEC_PER_SEC))
    );
    if (wait_result != 0 || captured_image == NULL) {
        if (captured_image != NULL) {
            CGImageRelease(captured_image);
        }
        copy_error(
            error_buffer,
            error_length,
            @"The selected display or window did not produce a frame. It may be protected or unavailable."
        );
        return 3;
    }
    size_t width = CGImageGetWidth(captured_image);
    size_t height = CGImageGetHeight(captured_image);
    if (width == 0 || height == 0 || width > 16384 || height > 16384
        || width * height > 64ull * 1024ull * 1024ull) {
        CGImageRelease(captured_image);
        copy_error(error_buffer, error_length, @"The selected source returned an invalid frame.");
        return 3;
    }
    unsigned char *buffer = calloc(width * height * 4, 1);
    if (buffer == NULL) {
        CGImageRelease(captured_image);
        copy_error(error_buffer, error_length, @"The captured frame could not be allocated.");
        return 4;
    }
    CGColorSpaceRef color_space = CGColorSpaceCreateDeviceRGB();
    CGContextRef context = CGBitmapContextCreate(
        buffer,
        width,
        height,
        8,
        width * 4,
        color_space,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
    );
    CGColorSpaceRelease(color_space);
    if (context == NULL) {
        free(buffer);
        CGImageRelease(captured_image);
        copy_error(error_buffer, error_length, @"The captured frame could not be decoded.");
        return 4;
    }
    CGContextSetBlendMode(context, kCGBlendModeCopy);
    CGContextDrawImage(context, CGRectMake(0, 0, (CGFloat)width, (CGFloat)height), captured_image);
    CGContextRelease(context);
    CGImageRelease(captured_image);
    *out_width = (int)width;
    *out_height = (int)height;
    *out_data = buffer;
    return 0;
}

void im_macos_free_buffer(unsigned char *data) {
    if (data != NULL) {
        free(data);
    }
}
