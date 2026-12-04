#import <Foundation/Foundation.h>
#include <sys/stat.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>

static int failure(NSError *error, char **message) {
    NSString *detail = error ? [NSString stringWithFormat:@"domain=%@ code=%ld: %@", error.domain, (long)error.code, error.localizedDescription] : @"Native resource state unavailable";
    *message = strdup(detail.UTF8String);
    return 0;
}
static int exception_failure(NSException *exception, char **message) {
    return failure([NSError errorWithDomain:@"macctl.native" code:2 userInfo:@{NSLocalizedDescriptionKey:[NSString stringWithFormat:@"Native API exception: %@", exception.name]}], message);
}
static int json_result(id value, char **output, char **message) {
    @try {
        if (![NSJSONSerialization isValidJSONObject:value]) {
            return failure([NSError errorWithDomain:@"macctl.native" code:2 userInfo:@{NSLocalizedDescriptionKey:@"Native response contains a non-JSON value or scalar root"}], message);
        }
        NSError *error = nil;
        NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:&error];
        if (!data) return failure(error, message);
        *output = malloc(data.length + 1);
        if (!*output) return failure([NSError errorWithDomain:NSPOSIXErrorDomain code:ENOMEM userInfo:nil], message);
        memcpy(*output, data.bytes, data.length);
        (*output)[data.length] = 0;
        return 1;
    } @catch (NSException *exception) {
        return exception_failure(exception, message);
    }
}
static id nullable(id value) { return value ?: [NSNull null]; }
static NSDictionary *cloud_status(NSURL *url, NSError **error) {
    NSArray *keys = @[NSURLIsUbiquitousItemKey, NSURLIsRegularFileKey, NSURLIsDirectoryKey, NSURLUbiquitousItemIsUploadedKey, NSURLUbiquitousItemIsUploadingKey, NSURLUbiquitousItemIsDownloadingKey, NSURLUbiquitousItemDownloadingStatusKey, NSURLUbiquitousItemHasUnresolvedConflictsKey, NSURLUbiquitousItemUploadingErrorKey, NSURLUbiquitousItemDownloadingErrorKey, NSURLVolumeUUIDStringKey];
    NSDictionary *values = [url resourceValuesForKeys:keys error:error];
    if (!values) return nil;
    NSString *raw = values[NSURLUbiquitousItemDownloadingStatusKey];
    NSString *status = [raw isEqual:NSURLUbiquitousItemDownloadingStatusCurrent] ? @"current" : [raw isEqual:NSURLUbiquitousItemDownloadingStatusDownloaded] ? @"downloaded" : [raw isEqual:NSURLUbiquitousItemDownloadingStatusNotDownloaded] ? @"not_downloaded" : nil;
    id upload = values[NSURLUbiquitousItemUploadingErrorKey];
    id download = values[NSURLUbiquitousItemDownloadingErrorKey];
    NSString *uploadError = [upload isKindOfClass:[NSError class]] ? [upload localizedDescription] : ((upload && upload != [NSNull null]) ? @"Unrecognized upload error state" : nil);
    NSString *downloadError = [download isKindOfClass:[NSError class]] ? [download localizedDescription] : ((download && download != [NSNull null]) ? @"Unrecognized download error state" : nil);
    return @{@"ubiquitous":nullable(values[NSURLIsUbiquitousItemKey]), @"regular_file":nullable(values[NSURLIsRegularFileKey]), @"directory":nullable(values[NSURLIsDirectoryKey]), @"uploaded":nullable(values[NSURLUbiquitousItemIsUploadedKey]), @"uploading":nullable(values[NSURLUbiquitousItemIsUploadingKey]), @"downloading":nullable(values[NSURLUbiquitousItemIsDownloadingKey]), @"download_status":nullable(status), @"conflicts":nullable(values[NSURLUbiquitousItemHasUnresolvedConflictsKey]), @"upload_error":nullable(uploadError), @"download_error":nullable(downloadError), @"volume_uuid":nullable(values[NSURLVolumeUUIDStringKey])};
}
int macctl_cloud_status(const char *path, char **output, char **message) {
    @autoreleasepool {
        @try {
            NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
            NSError *error = nil;
            NSDictionary *value = cloud_status(url, &error);
            return value ? json_result(value, output, message) : failure(error, message);
        } @catch (NSException *exception) { return exception_failure(exception, message); }
    }
}
// Freeze stat fields revealing a local edit; no content is read or hydrated.
struct macctl_identity { uint64_t device, inode, size; int64_t modified_sec, modified_nsec, changed_sec, changed_nsec; uint32_t uid, mode; };
static BOOL matches(const char *path, const struct macctl_identity *expected) {
    struct stat st;
    if (lstat(path, &st) != 0) return NO;
    return S_ISREG(st.st_mode) && st.st_dev == expected->device && st.st_ino == expected->inode && st.st_size == expected->size && st.st_mtimespec.tv_sec == expected->modified_sec && st.st_mtimespec.tv_nsec == expected->modified_nsec && st.st_ctimespec.tv_sec == expected->changed_sec && st.st_ctimespec.tv_nsec == expected->changed_nsec && st.st_uid == expected->uid && st.st_mode == expected->mode;
}
int macctl_cloud_evict(const char *path, const struct macctl_identity *expected, char **output, char **message) {
    @autoreleasepool {
        @try {
            NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
            NSError *error = nil;
            NSDictionary *status = cloud_status(url, &error);
            BOOL safe = status && [status[@"ubiquitous"] isEqual:@YES] && [status[@"regular_file"] isEqual:@YES] && [status[@"uploaded"] isEqual:@YES] && [status[@"uploading"] isEqual:@NO] && [status[@"downloading"] isEqual:@NO] && [status[@"conflicts"] isEqual:@NO] && [status[@"download_status"] isEqual:@"current"] && status[@"upload_error"] == [NSNull null] && status[@"download_error"] == [NSNull null] && matches(path, expected);
            if (!safe) return failure(error ?: [NSError errorWithDomain:@"macctl" code:1 userInfo:@{NSLocalizedDescriptionKey:@"iCloud state or file identity changed before eviction"}], message);
            // Apple's eviction API performs its own coordination. An outer coordinated
            // write is explicitly forbidden by that API and can deadlock.
            if (![[NSFileManager defaultManager] evictUbiquitousItemAtURL:url error:&error]) return failure(error, message);
            return json_result(@{@"accepted":@YES}, output, message);
        } @catch (NSException *exception) { return exception_failure(exception, message); }
    }
}
int macctl_plist_json(const unsigned char *bytes, size_t length, char **output, char **message) {
    @autoreleasepool {
        @try {
            NSError *error = nil;
            id value = [NSPropertyListSerialization propertyListWithData:[NSData dataWithBytes:bytes length:length] options:NSPropertyListImmutable format:NULL error:&error];
            return value ? json_result(value, output, message) : failure(error, message);
        } @catch (NSException *exception) { return exception_failure(exception, message); }
    }
}
