#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/ps/IOPowerSources.h>
#import <IOKit/ps/IOPSKeys.h>
#import <SystemConfiguration/SystemConfiguration.h>
#include <mach/mach.h>
#include <sys/sysctl.h>
#include <net/if.h>
#include <net/route.h>
#include <stdlib.h>
#include <string.h>

static NSDictionary *unavailable(NSString *reason) { return @{@"availability":@"unavailable", @"reason":reason}; }
static id numberSysctl(const char *name) {
    uint64_t value=0; size_t size=sizeof(value);
    return sysctlbyname(name,&value,&size,NULL,0)==0 ? @(value) : [NSNull null];
}
static NSDictionary *cpu(mach_port_t host) {
    host_cpu_load_info_data_t info={0}; mach_msg_type_number_t count=HOST_CPU_LOAD_INFO_COUNT;
    kern_return_t result=host_statistics(host,HOST_CPU_LOAD_INFO,(host_info_t)&info,&count);
    if(result!=KERN_SUCCESS) return unavailable(@"CPU counters denied by macOS");
    return @{@"availability":@"available",@"ticks":@[@(info.cpu_ticks[CPU_STATE_USER]),@(info.cpu_ticks[CPU_STATE_SYSTEM]),@(info.cpu_ticks[CPU_STATE_IDLE]),@(info.cpu_ticks[CPU_STATE_NICE])],@"logical_cores":@([NSProcessInfo processInfo].processorCount)};
}
static NSDictionary *memory(mach_port_t host) {
    vm_statistics64_data_t vm={0}; mach_msg_type_number_t count=HOST_VM_INFO64_COUNT;
    if(host_statistics64(host,HOST_VM_INFO64,(host_info64_t)&vm,&count)!=KERN_SUCCESS) return unavailable(@"Memory counters denied by macOS");
    vm_size_t page=0; if(host_page_size(host,&page)!=KERN_SUCCESS) return unavailable(@"Page size unavailable");
    struct xsw_usage swap={0}; size_t size=sizeof(swap);
    id swapUsed=sysctlbyname("vm.swapusage",&swap,&size,NULL,0)==0 ? @(swap.xsu_used) : [NSNull null];
    id pressure=numberSysctl("kern.memorystatus_vm_pressure_level");
    NSString *state=[pressure isKindOfClass:NSNumber.class] ? ([pressure unsignedIntValue]==1 ? @"normal" : [pressure unsignedIntValue]==2 ? @"warning" : [pressure unsignedIntValue]==4 ? @"critical" : @"unknown") : @"unknown";
    // Report physical categories explicitly; do not pretend this is Activity Monitor's App Memory calculation.
    return @{@"availability":@"available",@"total_bytes":numberSysctl("hw.memsize"),@"free_bytes":@((uint64_t)vm.free_count*page),@"active_bytes":@((uint64_t)vm.active_count*page),@"inactive_bytes":@((uint64_t)vm.inactive_count*page),@"wired_bytes":@((uint64_t)vm.wire_count*page),@"compressed_bytes":@((uint64_t)vm.compressor_page_count*page),@"purgeable_bytes":@((uint64_t)vm.purgeable_count*page),@"file_backed_bytes":@((uint64_t)vm.external_page_count*page),@"swap_used_bytes":swapUsed,@"pressure":state};
}
static NSDictionary *battery(void) {
    CFTypeRef info=IOPSCopyPowerSourcesInfo(); if(!info) return unavailable(@"Power source information unavailable");
    CFArrayRef list=IOPSCopyPowerSourcesList(info); NSMutableArray *sources=[NSMutableArray array];
    if(list) for(CFIndex i=0;i<CFArrayGetCount(list);i++) {
        NSDictionary *d=(__bridge NSDictionary *)IOPSGetPowerSourceDescription(info,CFArrayGetValueAtIndex(list,i));
        if(!d) continue;
        NSNumber *current=d[@kIOPSCurrentCapacityKey], *maximum=d[@kIOPSMaxCapacityKey];
        id percent=maximum.doubleValue>0 ? @(MIN(100,MAX(0,current.doubleValue/maximum.doubleValue*100))) : [NSNull null];
        [sources addObject:@{@"name":d[@kIOPSNameKey] ?: @"Power source",@"type":d[@kIOPSTypeKey] ?: @"unknown",@"percent":percent,@"charging":d[@kIOPSIsChargingKey] ?: [NSNull null],@"charged":d[@kIOPSIsChargedKey] ?: [NSNull null],@"power_source":d[@kIOPSPowerSourceStateKey] ?: @"unknown",@"minutes_to_empty":d[@kIOPSTimeToEmptyKey] ?: [NSNull null],@"minutes_to_full":d[@kIOPSTimeToFullChargeKey] ?: [NSNull null],@"health":d[@kIOPSBatteryHealthKey] ?: @"unknown"}];
    }
    if(list) CFRelease(list); CFRelease(info);
    NSMutableDictionary *result=[@{@"availability":sources.count ? @"available" : @"not_present",@"sources":sources} mutableCopy];
    io_service_t service=IOServiceGetMatchingService(kIOMainPortDefault,IOServiceMatching("AppleSmartBattery"));
    if(service) {
        CFMutableDictionaryRef props=NULL;
        if(IORegistryEntryCreateCFProperties(service,&props,kCFAllocatorDefault,0)==KERN_SUCCESS && props) {
            NSDictionary *p=(__bridge NSDictionary *)props;
            if([p[@"CycleCount"] isKindOfClass:NSNumber.class]) result[@"cycle_count"]=p[@"CycleCount"];
            NSNumber *max=p[@"AppleRawMaxCapacity"], *design=p[@"DesignCapacity"];
            if([max isKindOfClass:NSNumber.class] && [design isKindOfClass:NSNumber.class] && design.doubleValue>0) result[@"capacity_percent"]=@(MIN(100,max.doubleValue/design.doubleValue*100));
            CFRelease(props);
        }
        IOObjectRelease(service);
    }
    return result;
}
static NSDictionary *network(void) {
    int mib[6]={CTL_NET,PF_ROUTE,0,0,NET_RT_IFLIST2,0}; size_t length=0;
    if(sysctl(mib,6,NULL,&length,NULL,0)!=0 || length>16*1024*1024) return unavailable(@"Interface counters unavailable");
    NSMutableData *buffer=[NSMutableData dataWithLength:length];
    if(sysctl(mib,6,buffer.mutableBytes,&length,NULL,0)!=0) return unavailable(@"Interface list changed; retry sampling");
    NSMutableArray *interfaces=[NSMutableArray array]; char *cursor=buffer.mutableBytes, *end=cursor+length;
    // Address/multicast records have shorter headers than if_msghdr. Only the
    // common four-byte prefix may be read before checking the message type.
    struct route_prefix { uint16_t ifm_msglen; uint8_t version, ifm_type; };
    while(cursor+sizeof(struct route_prefix)<=end) {
        struct route_prefix *header=(void *)cursor;
        if(header->ifm_msglen<sizeof(*header) || cursor+header->ifm_msglen>end) break;
        if(header->ifm_type==RTM_IFINFO2 && header->ifm_msglen>=sizeof(struct if_msghdr2)) {
            struct if_msghdr2 *m=(void *)cursor; char name[IF_NAMESIZE]={0};
            if(if_indextoname(m->ifm_index,name) && !(m->ifm_flags&IFF_LOOPBACK)) {
                [interfaces addObject:@{@"id":@(m->ifm_index),@"name":@(name),@"up":@((BOOL)((m->ifm_flags&IFF_UP)!=0)),@"received_bytes":@(m->ifm_data.ifi_ibytes),@"sent_bytes":@(m->ifm_data.ifi_obytes)}];
            }
        }
        cursor+=header->ifm_msglen;
    }
    SCDynamicStoreRef store=SCDynamicStoreCreate(NULL,CFSTR("macctl monitors"),NULL,NULL);
    NSDictionary *route=store ? CFBridgingRelease(SCDynamicStoreCopyValue(store,CFSTR("State:/Network/Global/IPv4"))) : nil;
    if(!route && store) route=CFBridgingRelease(SCDynamicStoreCopyValue(store,CFSTR("State:/Network/Global/IPv6")));
    if(store) CFRelease(store);
    return @{@"availability":@"available",@"primary_interface":route[@"PrimaryInterface"] ?: [NSNull null],@"interfaces":interfaces};
}
static NSArray *volumes(void) {
    NSArray *keys=@[NSURLVolumeNameKey,NSURLVolumeTotalCapacityKey,NSURLVolumeAvailableCapacityKey,NSURLVolumeIsInternalKey,NSURLVolumeIsLocalKey,NSURLVolumeIsReadOnlyKey];
    NSMutableArray *items=[NSMutableArray array];
    for(NSURL *url in [[NSFileManager defaultManager] mountedVolumeURLsIncludingResourceValuesForKeys:keys options:NSVolumeEnumerationSkipHiddenVolumes]) {
        NSError *error=nil; NSDictionary *v=[url resourceValuesForKeys:keys error:&error];
        if(v) [items addObject:@{@"path":url.path,@"name":v[NSURLVolumeNameKey] ?: url.lastPathComponent,@"total_bytes":v[NSURLVolumeTotalCapacityKey] ?: [NSNull null],@"available_bytes":v[NSURLVolumeAvailableCapacityKey] ?: [NSNull null],@"internal":v[NSURLVolumeIsInternalKey] ?: [NSNull null],@"local":v[NSURLVolumeIsLocalKey] ?: [NSNull null],@"read_only":v[NSURLVolumeIsReadOnlyKey] ?: [NSNull null]}];
        else [items addObject:@{@"path":url.path,@"availability":@"unavailable",@"reason":error.localizedDescription ?: @"Volume unavailable"}];
    }
    return items;
}
static NSDictionary *devices(void) {
    io_iterator_t iterator=0;
    if(IOServiceGetMatchingServices(kIOMainPortDefault,IOServiceMatching("IOHIDDevice"),&iterator)!=KERN_SUCCESS) return unavailable(@"HID device registry unavailable");
    NSMutableArray *items=[NSMutableArray array]; io_service_t entry;
    while((entry=IOIteratorNext(iterator))) {
        CFMutableDictionaryRef props=NULL; uint64_t identifier=0; IORegistryEntryGetRegistryEntryID(entry,&identifier);
        if(IORegistryEntryCreateCFProperties(entry,&props,kCFAllocatorDefault,0)==KERN_SUCCESS && props) {
            NSDictionary *d=(__bridge NSDictionary *)props; NSString *product=d[@"Product"], *transport=d[@"Transport"];
            if([product isKindOfClass:NSString.class] && product.length && [transport isKindOfClass:NSString.class]) {
                NSMutableDictionary *item=[@{@"id":@(identifier),@"name":product,@"transport":transport} mutableCopy];
                if([d[@"BatteryPercent"] isKindOfClass:NSNumber.class]) item[@"battery_percent"]=d[@"BatteryPercent"];
                [items addObject:item];
            }
            CFRelease(props);
        }
        IOObjectRelease(entry);
        if(items.count>=128) break;
    }
    IOObjectRelease(iterator);
    return @{@"availability":@"available",@"scope":@"HID devices exposed by macOS; not all Bluetooth or iOS devices",@"items":items};
}
int macctl_monitor_snapshot(int details,char **output,char **message) {
    @autoreleasepool { @try {
        mach_port_t host=mach_host_self();
        NSMutableDictionary *value=[@{@"cpu":cpu(host),@"memory":memory(host),@"network":network(),@"battery":battery(),@"uptime_seconds":@([NSProcessInfo processInfo].systemUptime),@"sampled_at_unix_ms":@((uint64_t)(NSDate.date.timeIntervalSince1970*1000))} mutableCopy];
        NSString *thermal=@"unknown";
        switch ([NSProcessInfo processInfo].thermalState) {
            case NSProcessInfoThermalStateNominal: thermal=@"nominal"; break;
            case NSProcessInfoThermalStateFair: thermal=@"fair"; break;
            case NSProcessInfoThermalStateSerious: thermal=@"serious"; break;
            case NSProcessInfoThermalStateCritical: thermal=@"critical"; break;
            default: break;
        }
        value[@"thermal"]=@{@"state":thermal,@"source":@"NSProcessInfo.thermalState",@"temperature_celsius":[NSNull null],@"scope":@"System thermal pressure, not a temperature sensor"};
        if (@available(macOS 12.0, *)) value[@"low_power_mode"]=@([NSProcessInfo processInfo].lowPowerModeEnabled);
        mach_port_deallocate(mach_task_self(),host);
        if(details) { value[@"volumes"]=volumes(); value[@"devices"]=devices(); }
        NSError *error=nil; NSData *data=[NSJSONSerialization dataWithJSONObject:value options:0 error:&error];
        if(!data) { *message=strdup(error.localizedDescription.UTF8String); return 0; }
        *output=malloc(data.length+1); if(!*output) { *message=strdup("Allocation failed"); return 0; }
        memcpy(*output,data.bytes,data.length); (*output)[data.length]=0; return 1;
    } @catch(NSException *e) { *message=strdup(e.reason.UTF8String ?: "Native monitor exception"); return 0; } }
}
