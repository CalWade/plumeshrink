#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#include <copyfile.h>
#include <sys/attr.h>
#include <sys/stat.h>
#include <sys/sysctl.h>
#include <sys/xattr.h>
#include <errno.h>
#include <stdio.h>

static NSURL *file_url(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

int plume_image(const char *path, char *type, size_t size, uint64_t *values) {
    @autoreleasepool {
        CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)file_url(path), NULL);
        if (!source) return 0;
        NSString *uti = (__bridge NSString *)CGImageSourceGetType(source);
        BOOL raw = uti && [[UTType typeWithIdentifier:uti] conformsToType:UTTypeRAWImage];
        snprintf(type, size, "%s", raw ? "public.camera-raw-image" : (uti.UTF8String ?: ""));
        values[0] = CGImageSourceGetCount(source);
        NSDictionary *props = values[0] ? CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, 0, NULL)) : nil;
        values[1] = [props[(__bridge id)kCGImagePropertyPixelWidth] unsignedLongLongValue];
        values[2] = [props[(__bridge id)kCGImagePropertyPixelHeight] unsignedLongLongValue];
        values[3] = [props[(__bridge id)kCGImagePropertyHasAlpha] boolValue];
        values[4] = [props[(__bridge id)kCGImagePropertyDepth] unsignedLongLongValue];
        values[6] = [props[(__bridge id)kCGImagePropertyOrientation] unsignedLongLongValue];
        NSString *colorModel = props[(__bridge id)kCGImagePropertyColorModel];
        values[7] = [colorModel isEqualToString:(__bridge NSString *)kCGImagePropertyColorModelCMYK];
        values[8] = [colorModel isEqualToString:(__bridge NSString *)kCGImagePropertyColorModelGray];
        NSDictionary *global = CFBridgingRelease(CGImageSourceCopyProperties(source, NULL));
        values[5] = 0;
        for (NSString *container in @[@"{GIF}", @"{PNG}", @"{WebP}", @"{HEICS}"]) {
            NSNumber *loop = global[container][@"LoopCount"];
            if (loop) {
                uint64_t count = loop.unsignedLongLongValue;
                // ImageIO normalizes the container's loop field to total plays.
                values[5] = count == 0 ? UINT64_MAX : count - 1;
                break;
            }
        }
        CFRelease(source);
        return values[0] > 0 && values[1] > 0 && values[2] > 0;
    }
}

void *plume_open_image(const char *path) {
    @autoreleasepool { return CGImageSourceCreateWithURL((__bridge CFURLRef)file_url(path), NULL); }
}
void plume_close_image(void *source) { CFRelease(source); }

static int has_auxiliary(CGImageSourceRef source, CFStringRef type) {
    CFDictionaryRef info = CGImageSourceCopyAuxiliaryDataInfoAtIndex(source, 0, type);
    if (!info) return 0;
    CFRelease(info);
    return 1;
}

int plume_auxiliary(void *source) {
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 150000
    if (@available(macOS 15.0, *)) {
        if (has_auxiliary(source, kCGImageAuxiliaryDataTypeISOGainMap)) return 2;
    }
#endif
    if (has_auxiliary(source, kCGImageAuxiliaryDataTypeHDRGainMap)) return 2;
    const CFStringRef types[] = { kCGImageAuxiliaryDataTypeDepth,
        kCGImageAuxiliaryDataTypeDisparity, kCGImageAuxiliaryDataTypePortraitEffectsMatte };
    for (unsigned i = 0; i < sizeof(types)/sizeof(types[0]); i++) {
        if (has_auxiliary(source, types[i])) return 1;
    }
    return 0;
}
int plume_png_frame(void *source, size_t index, const char *output, uint32_t *duration) {
    @autoreleasepool {
        NSDictionary *props = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, index, NULL));
        for (NSString *container in @[@"{GIF}", @"{PNG}", @"{WebP}", @"{HEICS}"]) {
            NSDictionary *frame = props[container];
            NSNumber *delay = frame[@"UnclampedDelayTime"] ?: frame[@"DelayTime"];
            if (delay) { *duration = MAX(1, (uint32_t)llround(1000 * delay.doubleValue)); break; }
        }
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, index, NULL);
        if (!image) return EINVAL;
        CGImageDestinationRef dest = CGImageDestinationCreateWithURL((__bridge CFURLRef)file_url(output),
            CFSTR("public.png"), 1, NULL);
        BOOL ok = NO;
        if (dest) {
            CGImageDestinationAddImage(dest, image, NULL);
            ok = CGImageDestinationFinalize(dest);
            CFRelease(dest);
        }
        CGImageRelease(image);
        return ok ? 0 : (errno ?: EIO);
    }
}

static const char download_attr[] = "com.apple.quarantine";

static int download_record(const char *path, NSData **out) {
    ssize_t length = getxattr(path, download_attr, NULL, 0, 0, 0);
    if (length < 0) return (errno == ENOATTR || errno == ENOTSUP) ? 0 : errno;
    NSMutableData *data = [NSMutableData dataWithLength:(NSUInteger)length];
    ssize_t read = getxattr(path, download_attr, data.mutableBytes, data.length, 0, 0);
    if (read < 0) return errno;
    if (read != length) return EIO;
    *out = data;
    return 0;
}

static int copy_download_origin(const char *src, const char *dst) {
    @autoreleasepool {
        NSData *source = nil, *current = nil;
        int error = download_record(src, &source);
        if (error || !source) return error;
        error = download_record(dst, &current);
        if (error || [source isEqualToData:current]) return error;

        // copyfile may issue a fresh quarantine record, changing its timestamp and
        // dropping the originating app. Keep the destination's system-assigned flags.
        NSData *record = source;
        if (current) {
            NSData *separator = [NSData dataWithBytes:";" length:1];
            NSRange from = [source rangeOfData:separator options:0 range:NSMakeRange(0, source.length)];
            NSRange to = [current rangeOfData:separator options:0 range:NSMakeRange(0, current.length)];
            if (from.location == NSNotFound || to.location == NSNotFound) return 0;
            NSMutableData *merged = [[current subdataWithRange:NSMakeRange(0, to.location)] mutableCopy];
            [merged appendData:[source subdataWithRange:NSMakeRange(from.location, source.length - from.location)]];
            record = merged;
        }
        if (setxattr(dst, download_attr, record.bytes, record.length, 0, 0) != 0) return errno;
        NSData *written = nil;
        error = download_record(dst, &written);
        return error ? error : ([record isEqualToData:written] ? 0 : EIO);
    }
}

int plume_metadata(const char *src, const char *dst) {
    struct stat info;
    if (stat(src, &info) < 0) return errno;
    if (copyfile(src, dst, NULL, COPYFILE_XATTR) != 0) return errno;
    int error = copy_download_origin(src, dst);
    if (error) return error;
    // APFS can clamp birth time when updating modification time. Set both in one call.
    struct attrlist attrs = { .bitmapcount = ATTR_BIT_MAP_COUNT,
        .commonattr = ATTR_CMN_CRTIME | ATTR_CMN_MODTIME };
    struct { struct timespec created, modified; } times = { info.st_birthtimespec, info.st_mtimespec };
    if (setattrlist(dst, &attrs, &times, sizeof(times), 0) != 0) return errno;
    struct stat result;
    if (stat(dst, &result) != 0) return errno;
    if (info.st_mtimespec.tv_sec != result.st_mtimespec.tv_sec ||
        info.st_mtimespec.tv_nsec != result.st_mtimespec.tv_nsec ||
        info.st_birthtimespec.tv_sec != result.st_birthtimespec.tv_sec ||
        info.st_birthtimespec.tv_nsec != result.st_birthtimespec.tv_nsec) return EIO;
    return 0;
}

int plume_preview(const char *path, const char *output, size_t edge) {
    @autoreleasepool {
        CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)file_url(path), NULL);
        if (!source) return EINVAL;
        NSDictionary *options = @{
            (__bridge id)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
            (__bridge id)kCGImageSourceCreateThumbnailWithTransform: @YES,
            (__bridge id)kCGImageSourceThumbnailMaxPixelSize: @(edge),
        };
        CGImageRef thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
        CFRelease(source);
        if (!thumbnail) return EINVAL;
        size_t w = CGImageGetWidth(thumbnail), h = CGImageGetHeight(thumbnail);
        CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef pixels = CGBitmapContextCreate(NULL, w, h, 8, 0, srgb,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(srgb);
        if (pixels) {
            CGRect frame = CGRectMake(0, 0, w, h);
            CGContextClearRect(pixels, frame);
            CGContextDrawImage(pixels, frame, thumbnail);
        }
        CGImageRelease(thumbnail);
        if (!pixels) return EIO;
        CGImageRef preview = CGBitmapContextCreateImage(pixels);
        CGContextRelease(pixels);
        if (!preview) return EIO;
        CGImageDestinationRef destination = CGImageDestinationCreateWithURL(
            (__bridge CFURLRef)file_url(output), CFSTR("public.png"), 1, NULL);
        BOOL ok = NO;
        if (destination) {
            CGImageDestinationAddImage(destination, preview, NULL);
            ok = CGImageDestinationFinalize(destination);
            CFRelease(destination);
        }
        CGImageRelease(preview);
        return ok ? 0 : EIO;
    }
}

int plume_trash(const char *path, char *location, size_t length) {
    @autoreleasepool {
        NSError *error = nil;
        NSURL *result = nil;
        if ([[NSFileManager defaultManager] trashItemAtURL:file_url(path) resultingItemURL:&result error:&error]) {
            if (![result getFileSystemRepresentation:location maxLength:length]) location[0] = '\0';
            return 0;
        }
        NSError *underlying = error.userInfo[NSUnderlyingErrorKey];
        return [underlying.domain isEqual:NSPOSIXErrorDomain] ? (int)underlying.code : EACCES;
    }
}

int plume_publish(const char *from, const char *to, int swap) {
    return renamex_np(from, to, swap ? RENAME_SWAP : RENAME_EXCL) == 0 ? 0 : errno;
}

uint32_t plume_awake(void) {
    IOPMAssertionID identifier = kIOPMNullAssertionID;
    IOPMAssertionCreateWithName(kIOPMAssertionTypePreventUserIdleSystemSleep,
        kIOPMAssertionLevelOn, CFSTR("Plume media compression"), &identifier);
    return identifier;
}

void plume_release(uint32_t identifier) {
    if (identifier != kIOPMNullAssertionID) IOPMAssertionRelease(identifier);
}

int plume_image_workers(void) {
    int cores = 0;
    size_t length = sizeof(cores);
    if (sysctlbyname("hw.perflevel0.physicalcpu", &cores, &length, NULL, 0) != 0)
        sysctlbyname("hw.physicalcpu", &cores, &length, NULL, 0);
    return cores > 0 ? MIN(cores, 6) : 4;
}
