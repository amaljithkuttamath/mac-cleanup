#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
int macctl_trash(const char *path, char **destination, char **message) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        NSURL *result = nil;
        NSError *error = nil;
        BOOL ok = [[NSFileManager defaultManager] trashItemAtURL:url resultingItemURL:&result error:&error];
        if (!ok || !result) {
            *message = strdup(error ? [[error localizedDescription] UTF8String] : "Trash destination unavailable");
            return 0;
        }
        *destination = strdup([result fileSystemRepresentation]);
        return 1;
    }
}

// Resolve the source volume's existing user Trash without creating a directory or
// moving anything. POSIX readability is checked separately before execution.
int macctl_trash_directory(const char *path, char **directory, char **message, int *error_number) {
    @autoreleasepool {
        @try {
            NSURL *source = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
            NSError *error = nil;
            NSURL *trash = [[NSFileManager defaultManager] URLForDirectory:NSTrashDirectory
                inDomain:NSUserDomainMask appropriateForURL:source create:NO error:&error];
            if (!trash) {
                *error_number = ENOENT;
                if ([error.domain isEqualToString:NSPOSIXErrorDomain]) *error_number = (int)error.code;
                else if ([error.domain isEqualToString:NSCocoaErrorDomain]
                    && (error.code == NSFileReadNoPermissionError || error.code == NSFileWriteNoPermissionError)) *error_number = EACCES;
                *message = strdup(error ? error.localizedDescription.UTF8String : "Existing native Trash directory is unavailable");
                return 0;
            }
            const char *representation = trash.fileSystemRepresentation;
            if (!representation) {
                *error_number = EINVAL;
                *message = strdup("Native Trash directory has no filesystem representation");
                return 0;
            }
            *directory = strdup(representation);
            if (!*directory) { *error_number = ENOMEM; return 0; }
            return 1;
        } @catch (NSException *exception) {
            *error_number = EIO;
            *message = strdup("Native Trash directory lookup failed");
            return 0;
        }
    }
}
