#import <Foundation/Foundation.h>
#import <Vision/Vision.h>
#import <ImageIO/ImageIO.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>

// Called only with explicit, bounded user-selected paths. Reads from an O_NOFOLLOW
// descriptor, rejects dataless content, and never asks Photos or a cloud service to hydrate.
static VNFeaturePrintObservation *feature(NSString *path,NSString **reason) {
    int fd=open(path.fileSystemRepresentation,O_RDONLY|O_NOFOLLOW|O_NONBLOCK);
    if(fd<0){*reason=@"Cannot open local image";return nil;}
    struct stat before={0},after={0};
    if(fstat(fd,&before)!=0||!S_ISREG(before.st_mode)||before.st_size<=0||before.st_size>32*1024*1024||(before.st_flags&SF_DATALESS)) {close(fd);*reason=@"Image is not a local regular file within 32 MiB";return nil;}
    NSMutableData *data=[NSMutableData dataWithLength:(NSUInteger)before.st_size];
    size_t offset=0;
    while(offset<data.length){ssize_t n=read(fd,(char*)data.mutableBytes+offset,data.length-offset);if(n<=0){close(fd);*reason=@"Image read failed";return nil;}offset+=(size_t)n;}
    BOOL same=fstat(fd,&after)==0&&before.st_size==after.st_size&&before.st_mtimespec.tv_sec==after.st_mtimespec.tv_sec&&before.st_mtimespec.tv_nsec==after.st_mtimespec.tv_nsec&&before.st_ctimespec.tv_sec==after.st_ctimespec.tv_sec&&before.st_ctimespec.tv_nsec==after.st_ctimespec.tv_nsec;
    close(fd);if(!same){*reason=@"Image changed while reading";return nil;}
    CGImageSourceRef source=CGImageSourceCreateWithData((__bridge CFDataRef)data,NULL);
    if(!source){*reason=@"Image format could not be decoded";return nil;}
    NSDictionary *properties=CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source,0,NULL));
    double width=[properties[(__bridge NSString*)kCGImagePropertyPixelWidth] doubleValue],height=[properties[(__bridge NSString*)kCGImagePropertyPixelHeight] doubleValue];
    if(width<=0||height<=0||width*height>50000000){CFRelease(source);*reason=@"Image exceeds 50 megapixels or has invalid dimensions";return nil;}
    NSDictionary *options=@{(__bridge NSString*)kCGImageSourceCreateThumbnailFromImageAlways:@YES,(__bridge NSString*)kCGImageSourceThumbnailMaxPixelSize:@512,(__bridge NSString*)kCGImageSourceCreateThumbnailWithTransform:@YES,(__bridge NSString*)kCGImageSourceShouldCacheImmediately:@YES};
    CGImageRef thumb=CGImageSourceCreateThumbnailAtIndex(source,0,(__bridge CFDictionaryRef)options);CFRelease(source);
    if(!thumb){*reason=@"Image thumbnail could not be decoded";return nil;}
    VNGenerateImageFeaturePrintRequest *request=[VNGenerateImageFeaturePrintRequest new];request.revision=VNGenerateImageFeaturePrintRequestRevision2;
    VNImageRequestHandler *handler=[[VNImageRequestHandler alloc] initWithCGImage:thumb options:@{}];
    NSError *error=nil;BOOL success=[handler performRequests:@[request] error:&error];CGImageRelease(thumb);
    if(!success){*reason=error.localizedDescription ?: @"Vision feature request failed";return nil;}
    return request.results.firstObject;
}
int macctl_image_groups(const char *input,char **output,char **message) {
 @autoreleasepool { @try {
    NSData *bytes=[NSData dataWithBytes:input length:strlen(input)];NSError *error=nil;
    NSDictionary *params=[NSJSONSerialization JSONObjectWithData:bytes options:0 error:&error];
    NSArray *paths=params[@"paths"];double threshold=[params[@"threshold"] doubleValue];
    if(![paths isKindOfClass:NSArray.class]||paths.count>200){*message=strdup("Invalid image paths");return 0;}
    NSMutableArray *prints=[NSMutableArray array],*valid=[NSMutableArray array],*issues=[NSMutableArray array];
    NSTimeInterval start=NSProcessInfo.processInfo.systemUptime;BOOL truncated=NO;
    for(NSString *path in paths){@autoreleasepool{
      if(NSProcessInfo.processInfo.systemUptime-start>30){truncated=YES;break;}
      NSString *reason=nil;VNFeaturePrintObservation *print=feature(path,&reason);
      if(print){[prints addObject:print];[valid addObject:path];}
      else [issues addObject:@{@"path":path,@"reason":reason ?: @"No visual feature print"}];
    }}
    // Each group compares to a retained representative, not transitive chains of
    // increasingly different images. Similarity never authorizes automatic deletion.
    NSMutableIndexSet *assigned=[NSMutableIndexSet indexSet];NSMutableArray *groups=[NSMutableArray array];double closest=INFINITY;
    for(NSUInteger i=0;i<valid.count;i++){
      if([assigned containsIndex:i])continue;
      NSMutableArray *members=[NSMutableArray arrayWithObject:@{@"path":@{@"display":valid[i]},@"distance":@0}];
      for(NSUInteger j=i+1;j<valid.count;j++){
        if([assigned containsIndex:j])continue;
        float distance=0;NSError *comparison=nil;
        if(![prints[i] computeDistance:&distance toFeaturePrintObservation:prints[j] error:&comparison]) { [issues addObject:@{@"path":valid[j],@"reason":comparison.localizedDescription ?: @"Feature comparison failed"}]; continue; }
        closest=MIN(closest,distance);
        if(distance<=threshold){[members addObject:@{@"path":@{@"display":valid[j]},@"distance":@(distance)}];[assigned addIndex:j];}
      }
      if(members.count>1){[assigned addIndex:i];[groups addObject:@{@"id":[NSString stringWithFormat:@"image-%lu",(unsigned long)i],@"members":members,@"suggested_keeper":@{@"display":valid[i]},@"automatic_eligible":@NO}];}
    }
    NSDictionary *result=@{@"groups":groups,@"group_count":@(groups.count),@"images_compared":@(valid.count),@"errors":issues,@"truncated":@(truncated),@"algorithm":@"Apple Vision feature print revision 2, 512px thumbnail",@"threshold":@(threshold),@"closest_distance":isfinite(closest) ? @(closest) : [NSNull null],@"coverage":truncated||issues.count ? @"partial" : @"selected_local_images",@"selection":@"none_by_default"};
    NSData *encoded=[NSJSONSerialization dataWithJSONObject:result options:0 error:&error];
    if(!encoded){*message=strdup(error.localizedDescription.UTF8String);return 0;}
    *output=malloc(encoded.length+1);if(!*output){*message=strdup("Allocation failed");return 0;}
    memcpy(*output,encoded.bytes,encoded.length);(*output)[encoded.length]=0;return 1;
 }@catch(NSException *e){*message=strdup(e.reason.UTF8String ?: "Image analysis failed");return 0;} }
}
