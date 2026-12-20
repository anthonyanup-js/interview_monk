#import <Foundation/Foundation.h>
#import <AppKit/AppKit.h>
#import <CoreAudio/CoreAudio.h>
#import <AudioToolbox/AudioToolbox.h>
#import <libproc.h>
#import <stdatomic.h>
#import <stdio.h>
#import <stdlib.h>
#import <string.h>
#import <unistd.h>

#if defined(__MAC_OS_X_VERSION_MAX_ALLOWED) && __MAC_OS_X_VERSION_MAX_ALLOWED >= 140200
#import <CoreAudio/CATapDescription.h>
#import <CoreAudio/AudioHardwareTapping.h>
#define IM_HAS_CORE_AUDIO_TAPS 1
#else
#define IM_HAS_CORE_AUDIO_TAPS 0
#endif

#define IM_TAP_RING_CAPACITY (262144u)

typedef void (*im_macos_app_cb)(int32_t pid, const char *name, const char *bundle_id,
                                const char *path, uint64_t start_sec, uint64_t start_usec,
                                void *ctx);
typedef void (*im_macos_device_cb)(const char *uid, const char *name, int is_default, void *ctx);

typedef struct ImMacTapCapture {
    AudioObjectID tap_id;
    AudioObjectID aggregate_id;
    AudioDeviceIOProcID io_proc;
    AudioObjectID clock_device_id;
    UInt32 skip_input_buffers;
    double sample_rate;
    float *ring;
    size_t capacity;
    _Atomic size_t write_index;
    _Atomic size_t read_index;
    _Atomic uint64_t dropped;
    int running;
} ImMacTapCapture;

void im_macos_tap_stop(ImMacTapCapture *capture);

static void set_error(char *buffer, size_t length, const char *message) {
    if (buffer != NULL && length > 0) {
        snprintf(buffer, length, "%s", message);
    }
}

static int copy_string_property(AudioObjectID object, AudioObjectPropertySelector selector,
                                char *out, size_t out_len) {
    if (out == NULL || out_len == 0) {
        return 0;
    }
    CFStringRef value = NULL;
    UInt32 size = (UInt32)sizeof(value);
    AudioObjectPropertyAddress address = {
        selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain
    };
    OSStatus status = AudioObjectGetPropertyData(object, &address, 0, NULL, &size, &value);
    if (status != noErr || value == NULL) {
        return 0;
    }
    Boolean ok = CFStringGetCString(value, out, (CFIndex)out_len, kCFStringEncodingUTF8);
    CFRelease(value);
    return ok ? 1 : 0;
}

static AudioObjectID default_output_device(void) {
    AudioObjectID device = kAudioObjectUnknown;
    UInt32 size = (UInt32)sizeof(device);
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, &device) != noErr) {
        return kAudioObjectUnknown;
    }
    return device;
}

static int device_has_output_streams(AudioObjectID device) {
    AudioObjectPropertyAddress address = {
        kAudioDevicePropertyStreamConfiguration,
        kAudioDevicePropertyScopeOutput,
        kAudioObjectPropertyElementMain
    };
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(device, &address, 0, NULL, &size) != noErr || size == 0) {
        return 0;
    }
    AudioBufferList *list = (AudioBufferList *)malloc(size);
    if (list == NULL) {
        return 0;
    }
    OSStatus status = AudioObjectGetPropertyData(device, &address, 0, NULL, &size, list);
    int has_streams = status == noErr && list->mNumberBuffers > 0;
    free(list);
    return has_streams;
}

static UInt32 input_buffer_count(AudioObjectID device) {
    AudioObjectPropertyAddress address = {
        kAudioDevicePropertyStreamConfiguration,
        kAudioDevicePropertyScopeInput,
        kAudioObjectPropertyElementMain
    };
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(device, &address, 0, NULL, &size) != noErr || size == 0) {
        return 0;
    }
    AudioBufferList *list = (AudioBufferList *)malloc(size);
    if (list == NULL) {
        return 0;
    }
    OSStatus status = AudioObjectGetPropertyData(device, &address, 0, NULL, &size, list);
    UInt32 count = status == noErr ? list->mNumberBuffers : 0;
    free(list);
    return count;
}

static int device_uid_for_id(AudioObjectID device, char *buffer, size_t length) {
    return copy_string_property(device, kAudioDevicePropertyDeviceUID, buffer, length);
}

int im_macos_default_output_uid(char *buffer, size_t length) {
    AudioObjectID device = default_output_device();
    if (device == kAudioObjectUnknown) {
        return 0;
    }
    return device_uid_for_id(device, buffer, length);
}

int im_macos_device_exists(const char *uid) {
    if (uid == NULL || uid[0] == '\0') {
        return 0;
    }
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &address, 0, NULL, &size) != noErr || size == 0) {
        return 0;
    }
    UInt32 count = size / (UInt32)sizeof(AudioObjectID);
    AudioObjectID *devices = (AudioObjectID *)malloc(size);
    if (devices == NULL) {
        return 0;
    }
    int found = 0;
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, devices) == noErr) {
        char current[512];
        for (UInt32 index = 0; index < count; index++) {
            if (!device_has_output_streams(devices[index])) {
                continue;
            }
            current[0] = '\0';
            if (device_uid_for_id(devices[index], current, sizeof(current)) &&
                strcmp(current, uid) == 0) {
                found = 1;
                break;
            }
        }
    }
    free(devices);
    return found;
}

void im_macos_list_devices(im_macos_device_cb callback, void *context) {
    if (callback == NULL) {
        return;
    }
    @autoreleasepool {
        char default_uid[512];
        default_uid[0] = '\0';
        im_macos_default_output_uid(default_uid, sizeof(default_uid));
        AudioObjectPropertyAddress address = {
            kAudioHardwarePropertyDevices,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain
        };
        UInt32 size = 0;
        if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &address, 0, NULL, &size) != noErr || size == 0) {
            return;
        }
        UInt32 count = size / (UInt32)sizeof(AudioObjectID);
        AudioObjectID *devices = (AudioObjectID *)malloc(size);
        if (devices == NULL) {
            return;
        }
        if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, devices) == noErr) {
            for (UInt32 index = 0; index < count; index++) {
                AudioObjectID device = devices[index];
                if (!device_has_output_streams(device)) {
                    continue;
                }
                char uid[512];
                char name[512];
                uid[0] = '\0';
                name[0] = '\0';
                if (!device_uid_for_id(device, uid, sizeof(uid))) {
                    continue;
                }
                if (!copy_string_property(device, kAudioObjectPropertyName, name, sizeof(name))) {
                    snprintf(name, sizeof(name), "Output device");
                }
                callback(uid, name, strcmp(uid, default_uid) == 0 ? 1 : 0, context);
            }
        }
        free(devices);
    }
}

int im_macos_process_identity(int32_t pid, char *path, size_t path_len, uint64_t *start_sec,
                              uint64_t *start_usec) {
    if (pid <= 0) {
        return 0;
    }
    struct proc_bsdinfo info;
    int size = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, (int)sizeof(info));
    if (size != (int)sizeof(info)) {
        return 0;
    }
    if (info.pbi_status == 5) {
        // SZOMB
        return 0;
    }
    if (path != NULL && path_len > 0) {
        char buffer[PROC_PIDPATHINFO_MAXSIZE];
        int length = proc_pidpath(pid, buffer, (uint32_t)sizeof(buffer));
        if (length <= 0) {
            return 0;
        }
        snprintf(path, path_len, "%s", buffer);
    }
    if (start_sec != NULL) {
        *start_sec = (uint64_t)info.pbi_start_tvsec;
    }
    if (start_usec != NULL) {
        *start_usec = (uint64_t)info.pbi_start_tvusec;
    }
    return 1;
}

void im_macos_list_apps(im_macos_app_cb callback, void *context) {
    if (callback == NULL) {
        return;
    }
    @autoreleasepool {
        NSWorkspace *workspace = [NSWorkspace sharedWorkspace];
        pid_t own_pid = getpid();
        for (NSRunningApplication *app in workspace.runningApplications) {
            if (app.activationPolicy != NSApplicationActivationPolicyRegular) {
                continue;
            }
            pid_t pid = app.processIdentifier;
            if (pid <= 0 || pid == own_pid) {
                continue;
            }
            NSString *name = app.localizedName;
            if (name.length == 0) {
                continue;
            }
            NSString *bundle_id = app.bundleIdentifier ?: @"";
            NSString *path = app.executableURL.path ?: @"";
            uint64_t start_sec = 0;
            uint64_t start_usec = 0;
            char resolved_path[PROC_PIDPATHINFO_MAXSIZE];
            if (!im_macos_process_identity(pid, resolved_path, sizeof(resolved_path), &start_sec, &start_usec)) {
                continue;
            }
            if (path.length == 0) {
                path = [NSString stringWithUTF8String:resolved_path] ?: @"";
            }
            callback(pid, name.UTF8String, bundle_id.UTF8String, path.UTF8String,
                     start_sec, start_usec, context);
        }
    }
}

int im_macos_tap_supported(void) {
#if IM_HAS_CORE_AUDIO_TAPS
    if (@available(macOS 14.2, *)) {
        return 1;
    }
#endif
    return 0;
}

#if IM_HAS_CORE_AUDIO_TAPS

static AudioObjectID process_object_for_pid(pid_t pid) {
    AudioObjectID object = kAudioObjectUnknown;
    if (pid <= 0) {
        return object;
    }
    pid_t value = pid;
    UInt32 size = (UInt32)sizeof(object);
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyTranslatePIDToProcessObject,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address,
                                   (UInt32)sizeof(value), &value, &size, &object) != noErr) {
        return kAudioObjectUnknown;
    }
    return object;
}

static void add_process_tree_objects(pid_t pid, NSMutableArray<NSNumber *> *objects, int depth) {
    if (pid <= 0 || depth > 8) {
        return;
    }
    AudioObjectID object = process_object_for_pid(pid);
    if (object != kAudioObjectUnknown) {
        NSNumber *number = @(object);
        if (![objects containsObject:number]) {
            [objects addObject:number];
        }
    }
    pid_t children[1024];
    int count = proc_listchildpids(pid, children, (int)sizeof(children));
    if (count <= 0) {
        return;
    }
    int limit = count;
    if (limit > (int)(sizeof(children) / sizeof(children[0]))) {
        limit = (int)(sizeof(children) / sizeof(children[0]));
    }
    for (int index = 0; index < limit; index++) {
        add_process_tree_objects(children[index], objects, depth + 1);
    }
}

static OSStatus im_tap_io_proc(AudioDeviceID device, const AudioTimeStamp *now,
                               const AudioBufferList *input_data, const AudioTimeStamp *input_time,
                               AudioBufferList *output_data, const AudioTimeStamp *output_time,
                               void *client_data) {
    (void)device;
    (void)now;
    (void)input_time;
    (void)output_data;
    (void)output_time;
    ImMacTapCapture *capture = (ImMacTapCapture *)client_data;
    if (capture == NULL || input_data == NULL || capture->ring == NULL) {
        return noErr;
    }
    const AudioBufferList *list = input_data;
    UInt32 first_buffer = capture->skip_input_buffers;
    if (first_buffer >= list->mNumberBuffers) {
        return noErr;
    }
    UInt32 total_channels = 0;
    UInt32 frames = UINT32_MAX;
    for (UInt32 index = first_buffer; index < list->mNumberBuffers; index++) {
        const AudioBuffer *buffer = &list->mBuffers[index];
        UInt32 channels = buffer->mNumberChannels;
        if (channels == 0 || buffer->mData == NULL) {
            continue;
        }
        total_channels += channels;
        UInt32 buffer_frames = buffer->mDataByteSize / (UInt32)(sizeof(float) * channels);
        if (buffer_frames < frames) {
            frames = buffer_frames;
        }
    }
    if (total_channels == 0 || frames == UINT32_MAX || frames == 0) {
        return noErr;
    }
    for (UInt32 frame = 0; frame < frames; frame++) {
        float sum = 0.0f;
        for (UInt32 index = first_buffer; index < list->mNumberBuffers; index++) {
            const AudioBuffer *buffer = &list->mBuffers[index];
            UInt32 channels = buffer->mNumberChannels;
            if (channels == 0 || buffer->mData == NULL) {
                continue;
            }
            const float *samples = (const float *)buffer->mData;
            for (UInt32 channel = 0; channel < channels; channel++) {
                sum += samples[frame * channels + channel];
            }
        }
        float mono = sum / (float)total_channels;
        size_t write_index = atomic_load_explicit(&capture->write_index, memory_order_relaxed);
        size_t read_index = atomic_load_explicit(&capture->read_index, memory_order_acquire);
        if (write_index - read_index >= capture->capacity) {
            atomic_fetch_add_explicit(&capture->dropped, 1, memory_order_relaxed);
            continue;
        }
        capture->ring[write_index % capture->capacity] = mono;
        atomic_store_explicit(&capture->write_index, write_index + 1, memory_order_release);
    }
    return noErr;
}

static ImMacTapCapture *im_macos_tap_start_impl(int32_t pid, const char *device_uid,
                                               double *out_sample_rate, char *error_buffer,
                                               size_t error_length) {
    @autoreleasepool {
        NSString *clock_uid = nil;
        if (device_uid != NULL && device_uid[0] != '\0') {
            NSString *requested = [NSString stringWithUTF8String:device_uid];
            if (requested == nil || !im_macos_device_exists(device_uid)) {
                set_error(error_buffer, error_length,
                          "The selected output device is no longer available. Choose another source.");
                return NULL;
            }
            clock_uid = requested;
        } else {
            char default_uid[512];
            default_uid[0] = '\0';
            if (!im_macos_default_output_uid(default_uid, sizeof(default_uid))) {
                set_error(error_buffer, error_length,
                          "No active output device is available for system audio capture.");
                return NULL;
            }
            clock_uid = [NSString stringWithUTF8String:default_uid];
        }
        if (clock_uid == nil) {
            set_error(error_buffer, error_length, "The output device identity could not be read.");
            return NULL;
        }
        NSString *clock_uid_copy = [clock_uid copy];

        CATapDescription *description = nil;
        if (pid > 0) {
            NSMutableArray<NSNumber *> *objects = [NSMutableArray array];
            add_process_tree_objects((pid_t)pid, objects, 0);
            if (objects.count == 0) {
                set_error(error_buffer, error_length,
                          "The selected app is not producing audio or exited. Choose another source.");
                return NULL;
            }
            description = [[CATapDescription alloc]
                initStereoMixdownOfProcesses:objects];
        } else {
            NSMutableArray<NSNumber *> *excluded = [NSMutableArray array];
            AudioObjectID own_object = process_object_for_pid(getpid());
            if (own_object != kAudioObjectUnknown) {
                [excluded addObject:@(own_object)];
            }
            description = [[CATapDescription alloc]
                initExcludingProcesses:excluded
                           andDeviceUID:clock_uid_copy
                             withStream:0];
        }
        if (description == nil) {
            set_error(error_buffer, error_length, "System audio capture could not be described.");
            return NULL;
        }
        description.UUID = [NSUUID UUID];
        description.name = @"Interview Monk";
        [description setPrivate:YES];
        description.muteBehavior = CATapUnmuted;

        ImMacTapCapture *capture = (ImMacTapCapture *)calloc(1, sizeof(ImMacTapCapture));
        if (capture == NULL) {
            set_error(error_buffer, error_length, "System audio capture memory could not be allocated.");
            return NULL;
        }
        capture->tap_id = kAudioObjectUnknown;
        capture->aggregate_id = kAudioObjectUnknown;
        capture->clock_device_id = kAudioObjectUnknown;
        capture->capacity = IM_TAP_RING_CAPACITY;
        capture->ring = (float *)calloc(capture->capacity, sizeof(float));
        if (capture->ring == NULL) {
            free(capture);
            set_error(error_buffer, error_length, "System audio capture memory could not be allocated.");
            return NULL;
        }
        atomic_init(&capture->write_index, 0);
        atomic_init(&capture->read_index, 0);
        atomic_init(&capture->dropped, 0);

        OSStatus status = AudioHardwareCreateProcessTap(description, &capture->tap_id);
        if (status != noErr || capture->tap_id == kAudioObjectUnknown) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length,
                      "System audio capture could not start. Check System Audio Recording permission and the selected source.");
            return NULL;
        }

        AudioStreamBasicDescription format;
        memset(&format, 0, sizeof(format));
        UInt32 format_size = (UInt32)sizeof(format);
        AudioObjectPropertyAddress format_address = {
            kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain
        };
        status = AudioObjectGetPropertyData(capture->tap_id, &format_address, 0, NULL, &format_size, &format);
        if (status != noErr || format.mSampleRate <= 0.0 ||
            !(format.mFormatFlags & kAudioFormatFlagIsFloat) || format.mBitsPerChannel != 32) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length,
                      "The selected source uses an unsupported audio format on this Mac.");
            return NULL;
        }
        capture->sample_rate = format.mSampleRate;

        char tap_uid_buffer[512];
        tap_uid_buffer[0] = '\0';
        NSString *tap_uid = nil;
        if (copy_string_property(capture->tap_id, kAudioTapPropertyUID, tap_uid_buffer,
                                 sizeof(tap_uid_buffer))) {
            tap_uid = [NSString stringWithUTF8String:tap_uid_buffer];
        }
        if (tap_uid == nil) {
            tap_uid = description.UUID.UUIDString;
        }

        NSString *aggregate_uid = [NSString stringWithFormat:@"com.ej-anthony_anup.interview_monk.tap.%@",
                                                             [NSUUID UUID].UUIDString];
        NSString *aggregate_name = @"Interview Monk Audio";
        NSString *key_name =
            [NSString stringWithUTF8String:kAudioAggregateDeviceNameKey];
        NSString *key_uid =
            [NSString stringWithUTF8String:kAudioAggregateDeviceUIDKey];
        NSString *key_main_sub_device =
            [NSString stringWithUTF8String:kAudioAggregateDeviceMainSubDeviceKey];
        NSString *key_private =
            [NSString stringWithUTF8String:kAudioAggregateDeviceIsPrivateKey];
        NSString *key_stacked =
            [NSString stringWithUTF8String:kAudioAggregateDeviceIsStackedKey];
        NSString *key_tap_autostart =
            [NSString stringWithUTF8String:kAudioAggregateDeviceTapAutoStartKey];
        NSString *key_sub_device_list =
            [NSString stringWithUTF8String:kAudioAggregateDeviceSubDeviceListKey];
        NSString *key_tap_list =
            [NSString stringWithUTF8String:kAudioAggregateDeviceTapListKey];
        NSString *key_sub_device_uid =
            [NSString stringWithUTF8String:kAudioSubDeviceUIDKey];
        NSString *key_sub_tap_uid =
            [NSString stringWithUTF8String:kAudioSubTapUIDKey];
        NSString *key_sub_tap_drift =
            [NSString stringWithUTF8String:kAudioSubTapDriftCompensationKey];
        NSDictionary *aggregate_description = @{
            key_name : aggregate_name,
            key_uid : aggregate_uid,
            key_main_sub_device : clock_uid_copy,
            key_private : @YES,
            key_stacked : @NO,
            key_tap_autostart : @YES,
            key_sub_device_list : @[ @{ key_sub_device_uid : clock_uid_copy } ],
            key_tap_list : @[
                @{
                    key_sub_tap_uid : tap_uid,
                    key_sub_tap_drift : @YES,
                }
            ],
        };
        status = AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)aggregate_description,
                                                    &capture->aggregate_id);
        if (status != noErr || capture->aggregate_id == kAudioObjectUnknown) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length,
                      "The system audio capture device could not be created.");
            return NULL;
        }

        char clock_uid_string[512];
        if (![clock_uid_copy getCString:clock_uid_string
                              maxLength:sizeof(clock_uid_string)
                               encoding:NSUTF8StringEncoding]) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length, "The output device identity could not be read.");
            return NULL;
        }
        AudioObjectPropertyAddress devices_address = {
            kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain
        };
        UInt32 devices_size = 0;
        if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &devices_address, 0, NULL,
                                           &devices_size) == noErr && devices_size > 0) {
            UInt32 count = devices_size / (UInt32)sizeof(AudioObjectID);
            AudioObjectID *devices = (AudioObjectID *)malloc(devices_size);
            if (devices != NULL) {
                if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &devices_address, 0, NULL,
                                               &devices_size, devices) == noErr) {
                    char current[512];
                    for (UInt32 index = 0; index < count; index++) {
                        current[0] = '\0';
                        if (device_uid_for_id(devices[index], current, sizeof(current)) &&
                            strcmp(current, clock_uid_string) == 0) {
                            capture->clock_device_id = devices[index];
                            break;
                        }
                    }
                }
                free(devices);
            }
        }
        if (capture->clock_device_id != kAudioObjectUnknown) {
            capture->skip_input_buffers = input_buffer_count(capture->clock_device_id);
        }

        status = AudioDeviceCreateIOProcID(capture->aggregate_id, im_tap_io_proc, capture,
                                           &capture->io_proc);
        if (status != noErr || capture->io_proc == NULL) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length,
                      "System audio capture could not attach its audio callback.");
            return NULL;
        }
        status = AudioDeviceStart(capture->aggregate_id, capture->io_proc);
        if (status != noErr) {
            im_macos_tap_stop(capture);
            set_error(error_buffer, error_length,
                      "System audio capture could not start. Check System Audio Recording permission and the selected source.");
            return NULL;
        }
        capture->running = 1;
        if (out_sample_rate != NULL) {
            *out_sample_rate = capture->sample_rate;
        }
        return capture;
    }
}

#endif

ImMacTapCapture *im_macos_tap_start(int32_t pid, const char *device_uid, double *out_sample_rate,
                                    char *error_buffer, size_t error_length) {
#if IM_HAS_CORE_AUDIO_TAPS
    if (@available(macOS 14.2, *)) {
        return im_macos_tap_start_impl(pid, device_uid, out_sample_rate, error_buffer, error_length);
    }
#endif
    set_error(error_buffer, error_length,
              "Core Audio process taps require macOS 14.2 or later.");
    return NULL;
}

void im_macos_tap_stop(ImMacTapCapture *capture) {
    if (capture == NULL) {
        return;
    }
    if (capture->io_proc != NULL && capture->aggregate_id != kAudioObjectUnknown) {
        if (capture->running) {
            AudioDeviceStop(capture->aggregate_id, capture->io_proc);
            capture->running = 0;
        }
        AudioDeviceDestroyIOProcID(capture->aggregate_id, capture->io_proc);
        capture->io_proc = NULL;
    }
    if (capture->aggregate_id != kAudioObjectUnknown) {
        AudioHardwareDestroyAggregateDevice(capture->aggregate_id);
        capture->aggregate_id = kAudioObjectUnknown;
    }
    if (capture->tap_id != kAudioObjectUnknown) {
        AudioHardwareDestroyProcessTap(capture->tap_id);
        capture->tap_id = kAudioObjectUnknown;
    }
    free(capture->ring);
    capture->ring = NULL;
    free(capture);
}

size_t im_macos_tap_read(ImMacTapCapture *capture, float *out, size_t max_samples) {
    if (capture == NULL || out == NULL || max_samples == 0 || capture->ring == NULL) {
        return 0;
    }
    size_t read_index = atomic_load_explicit(&capture->read_index, memory_order_relaxed);
    size_t write_index = atomic_load_explicit(&capture->write_index, memory_order_acquire);
    size_t available = write_index - read_index;
    size_t count = available < max_samples ? available : max_samples;
    for (size_t index = 0; index < count; index++) {
        out[index] = capture->ring[(read_index + index) % capture->capacity];
    }
    atomic_store_explicit(&capture->read_index, read_index + count, memory_order_release);
    return count;
}

uint64_t im_macos_tap_take_dropped(ImMacTapCapture *capture) {
    if (capture == NULL) {
        return 0;
    }
    return atomic_exchange_explicit(&capture->dropped, 0, memory_order_relaxed);
}
