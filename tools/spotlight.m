// Persistent Spotlight adapter for the synthetic filename benchmark.
// xcrun clang -fobjc-arc -O2 -framework Foundation -framework CoreServices \
//   tools/spotlight.m -o spotlight
#import <CoreServices/CoreServices.h>
#import <Foundation/Foundation.h>
#include <stdio.h>
#include <string.h>

static int fail(const char *message) {
    fprintf(stderr, "Spotlight benchmark: %s\n", message);
    return 1;
}

static NSArray<NSString *> *lookup(NSArray<NSString *> *scope, NSString *token) {
    NSString *expression = [NSString stringWithFormat:@"kMDItemFSName == \"%@*\"cd", token];
    MDQueryRef query = MDQueryCreate(kCFAllocatorDefault, (__bridge CFStringRef)expression,
                                     NULL, NULL);
    if (!query) return nil;
    MDQuerySetSearchScope(query, (__bridge CFArrayRef)scope, 0);
    MDQuerySetMaxCount(query, 5);
    if (!MDQueryExecute(query, kMDQuerySynchronous)) {
        CFRelease(query);
        return nil;
    }

    NSMutableArray<NSString *> *matches = [NSMutableArray array];
    CFIndex count = MDQueryGetResultCount(query);
    for (CFIndex i = 0; i < count; ++i) {
        MDItemRef item = (MDItemRef)MDQueryGetResultAtIndex(query, i);
        NSString *path = item ? CFBridgingRelease(MDItemCopyAttribute(item, kMDItemPath)) : nil;
        // The fixture is flat. Never accept a match from another folder.
        if (![path isKindOfClass:[NSString class]] ||
            ![path.stringByDeletingLastPathComponent isEqualToString:scope.firstObject]) {
            CFRelease(query);
            return nil;
        }
        [matches addObject:path.lastPathComponent];
    }
    CFRelease(query);
    return matches;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2 || argv[1][0] != '/') return fail("expected an absolute folder path");
        NSString *root = [NSString stringWithUTF8String:argv[1]].stringByResolvingSymlinksInPath;
        BOOL folder = NO;
        if (!root || [root isEqualToString:@"/"] ||
            ![[NSFileManager defaultManager] fileExistsAtPath:root isDirectory:&folder] || !folder)
            return fail("invalid fixture folder");
        NSArray *scope = @[root];
        char line[32];
        while (fgets(line, sizeof(line), stdin)) {
            @autoreleasepool {
                // Only generated ASCII tokens may enter the query language.
                if (strlen(line) != 11 || strncmp(line, "quartz", 6) ||
                    strspn(line + 6, "0123456789") != 4 || line[10] != '\n')
                    return fail("expected a quartzNNNN token");
                line[10] = '\0';
                NSArray *names = lookup(scope, [NSString stringWithUTF8String:line]);
                if (!names) return fail("query failed or returned an invalid path");
                NSData *json = [NSJSONSerialization dataWithJSONObject:names options:0 error:NULL];
                if (!json || fwrite(json.bytes, 1, json.length, stdout) != json.length ||
                    putchar('\n') == EOF || fflush(stdout) == EOF)
                    return fail("cannot write results");
            }
        }
        return ferror(stdin) ? fail("cannot read query") : 0;
    }
}
