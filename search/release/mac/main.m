// Keep Finder's process, bundle ID, icon and menu while running the shared Tk UI.
#import <Cocoa/Cocoa.h>
#include <Python.h>
#include <sys/stat.h>

static void require_ok(PyStatus status) {
    if (PyStatus_Exception(status)) Py_ExitStatusException(status);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        umask(0077);
        NSString *mac = [[[NSProcessInfo processInfo] arguments] firstObject];
        mac = [[mac stringByStandardizingPath] stringByDeletingLastPathComponent];
        if (![mac isAbsolutePath]) mac = [[[NSFileManager defaultManager] currentDirectoryPath] stringByAppendingPathComponent:mac];
        NSString *resources = [[mac stringByDeletingLastPathComponent] stringByAppendingPathComponent:@"Resources"];
        NSString *home = [resources stringByAppendingPathComponent:@"runtime"];
        NSString *worker = [mac stringByAppendingPathComponent:@"ShayFindWorker"];
        NSString *scripts = [resources stringByAppendingPathComponent:@"search"];
        NSString *script = @"portable.py";
        int skip = 1;
#ifdef WORKER
        // The helper cannot run arbitrary Python scripts, shell commands or -c.
        if (argc < 5 || strcmp(argv[1], "-I") || strcmp(argv[2], "-B") || strcmp(argv[3], "-u")) return 2;
        NSString *requested = [NSString stringWithUTF8String:argv[4]];
        script = [requested lastPathComponent];
        if (!([script isEqual:@"server.py"] || [script isEqual:@"install_packs.py"]) ||
            ![requested isEqual:[scripts stringByAppendingPathComponent:script]]) return 2;
        skip = 5;
#else
        if (argc == 2 && !strcmp(argv[1], "--check-service")) {
            script = @"check_port.py";
            skip = 2;
        } else if (argc > 1 && strncmp(argv[1], "-psn_", 5) == 0) {
            skip = argc;
        } else if (argc > 1 && !(argc == 2 && !strcmp(argv[1], "--self-test"))) return 2;
        setenv("TCL_LIBRARY", [[home stringByAppendingPathComponent:@"lib/tcl9.0"] fileSystemRepresentation], 1);
        setenv("TK_LIBRARY", [[home stringByAppendingPathComponent:@"lib/tk9.0"] fileSystemRepresentation], 1);
#endif
        NSString *path = [scripts stringByAppendingPathComponent:script];
        PyConfig config;
        PyConfig_InitIsolatedConfig(&config);
        config.write_bytecode = 0;
        config.buffered_stdio = 0;
        config.parse_argv = 0;
        require_ok(PyConfig_SetBytesString(&config, &config.home, home.fileSystemRepresentation));
        require_ok(PyConfig_SetBytesString(&config, &config.executable, worker.fileSystemRepresentation));
        require_ok(PyConfig_SetBytesString(&config, &config.program_name, argv[0]));
        require_ok(PyConfig_SetBytesString(&config, &config.run_filename, path.fileSystemRepresentation));
        argv[skip - 1] = (char *)path.fileSystemRepresentation;
        require_ok(PyConfig_SetBytesArgv(&config, argc - skip + 1, argv + skip - 1));
        require_ok(Py_InitializeFromConfig(&config));
        PyConfig_Clear(&config);
        return Py_RunMain();
    }
}
