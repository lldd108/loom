#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <fcntl.h>
#include <limits.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

typedef void (*LoomJsCallback)(const char *json_utf8);

static LoomJsCallback g_js_callback = NULL;
static NSMutableArray<NSString *> *g_allowed_roots = nil;
static const off_t kMaxLocalAssetBytes = 20 * 1024 * 1024; // 20 MiB

static NSString *loomCanonicalPath(NSString *rawPath) {
    if (!rawPath || rawPath.length == 0) return nil;
    char resolved[PATH_MAX];
    if (realpath(rawPath.fileSystemRepresentation, resolved) == NULL) {
        return nil;
    }
    return [[NSFileManager defaultManager] stringWithFileSystemRepresentation:resolved
                                                                       length:strlen(resolved)];
}

static BOOL loomPathWithinAllowedRoots(NSString *canonicalPath) {
    if (!canonicalPath || canonicalPath.length == 0) return NO;
    @synchronized (g_allowed_roots) {
        for (NSString *root in g_allowed_roots) {
            if ([canonicalPath isEqualToString:root]) {
                return YES;
            }
            NSString *prefix = [root hasSuffix:@"/"] ? root : [root stringByAppendingString:@"/"];
            if ([canonicalPath hasPrefix:prefix]) {
                return YES;
            }
        }
    }
    return NO;
}

@interface LoomLocalAssetHandler : NSObject <WKURLSchemeHandler>
@end

@implementation LoomLocalAssetHandler

+ (NSString *)allowedImageMimeTypeForExtension:(NSString *)ext {
    NSString *lower = [ext lowercaseString];
    if ([lower isEqualToString:@"png"]) return @"image/png";
    if ([lower isEqualToString:@"jpg"] || [lower isEqualToString:@"jpeg"]) return @"image/jpeg";
    if ([lower isEqualToString:@"gif"]) return @"image/gif";
    if ([lower isEqualToString:@"webp"]) return @"image/webp";
    if ([lower isEqualToString:@"svg"]) return @"image/svg+xml";
    if ([lower isEqualToString:@"avif"]) return @"image/avif";
    if ([lower isEqualToString:@"ico"]) return @"image/x-icon";
    if ([lower isEqualToString:@"bmp"]) return @"image/bmp";
    return nil;
}

- (void)webView:(WKWebView *)webView startURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
    NSURL *url = urlSchemeTask.request.URL;
    NSURLComponents *comps = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
    NSString *filePath = nil;
    for (NSURLQueryItem *item in comps.queryItems) {
        if ([item.name isEqualToString:@"path"]) {
            filePath = item.value;
            break;
        }
    }
    if (!filePath || filePath.length == 0) {
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:400 userInfo:nil]];
        return;
    }

    NSString *canonical = loomCanonicalPath(filePath);
    if (!canonical || !loomPathWithinAllowedRoots(canonical)) {
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:403 userInfo:nil]];
        return;
    }

    NSString *mime = [LoomLocalAssetHandler allowedImageMimeTypeForExtension:canonical.pathExtension];
    if (!mime) {
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:403 userInfo:nil]];
        return;
    }

    int fd = open(canonical.fileSystemRepresentation, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) {
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:404 userInfo:nil]];
        return;
    }

    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size < 0 || st.st_size > kMaxLocalAssetBytes) {
        close(fd);
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:403 userInfo:nil]];
        return;
    }

    NSMutableData *data = [NSMutableData dataWithCapacity:(NSUInteger)st.st_size];
    uint8_t buf[16384];
    ssize_t n = 0;
    while ((n = read(fd, buf, sizeof(buf))) > 0) {
        if ((off_t)(data.length + (NSUInteger)n) > kMaxLocalAssetBytes) {
            close(fd);
            [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:413 userInfo:nil]];
            return;
        }
        [data appendBytes:buf length:(NSUInteger)n];
    }
    close(fd);
    if (n < 0) {
        [urlSchemeTask didFailWithError:[NSError errorWithDomain:@"LoomReader" code:500 userInfo:nil]];
        return;
    }

    NSDictionary<NSString *, NSString *> *headers = @{
        @"Content-Type": mime,
        @"Content-Length": [NSString stringWithFormat:@"%lu", (unsigned long)data.length],
        @"Cache-Control": @"no-cache",
        @"X-Content-Type-Options": @"nosniff",
    };
    NSHTTPURLResponse *resp = [[NSHTTPURLResponse alloc] initWithURL:url
                                                          statusCode:200
                                                         HTTPVersion:@"HTTP/1.1"
                                                        headerFields:headers];
    [urlSchemeTask didReceiveResponse:resp];
    [urlSchemeTask didReceiveData:data];
    [urlSchemeTask didFinish];
}

- (void)webView:(WKWebView *)webView stopURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
}

@end

@interface LoomReaderDelegate : NSObject <NSApplicationDelegate, NSWindowDelegate, WKScriptMessageHandler, WKNavigationDelegate>
@property (nonatomic, strong) NSWindow *window;
@property (nonatomic, strong) WKWebView *webView;
@property (nonatomic, copy) NSString *htmlContent;
- (void)hideAndReturnFocus;
- (void)bringToFront;
- (void)evalJavaScript:(NSString *)script;
- (void)setWindowTitle:(NSString *)title;
@end

static LoomReaderDelegate *g_delegate = nil;

@implementation LoomReaderDelegate

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    [self setupMenus];
    [self setupWindow];
    [self bringToFront];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    return NO;
}

- (void)setupMenus {
    NSMenu *mainMenu = [[NSMenu alloc] init];

    NSMenuItem *appItem = [[NSMenuItem alloc] init];
    NSMenu *appMenu = [[NSMenu alloc] initWithTitle:@"Loom Reader"];
    [appMenu addItemWithTitle:@"隐藏 Loom Reader" action:@selector(hideWindowAction:) keyEquivalent:@"h"];
    [appMenu addItem:[NSMenuItem separatorItem]];
    [appMenu addItemWithTitle:@"退出 Loom Reader" action:@selector(terminate:) keyEquivalent:@"q"];
    appItem.submenu = appMenu;
    [mainMenu addItem:appItem];

    NSMenuItem *fileItem = [[NSMenuItem alloc] init];
    NSMenu *fileMenu = [[NSMenu alloc] initWithTitle:@"文件"];
    [fileMenu addItemWithTitle:@"关闭窗口" action:@selector(hideWindowAction:) keyEquivalent:@"w"];
    fileItem.submenu = fileMenu;
    [mainMenu addItem:fileItem];

    NSMenuItem *editItem = [[NSMenuItem alloc] init];
    NSMenu *editMenu = [[NSMenu alloc] initWithTitle:@"编辑"];
    [editMenu addItemWithTitle:@"复制" action:@selector(copy:) keyEquivalent:@"c"];
    [editMenu addItemWithTitle:@"全选" action:@selector(selectAll:) keyEquivalent:@"a"];
    editItem.submenu = editMenu;
    [mainMenu addItem:editItem];

    NSApp.mainMenu = mainMenu;
}

- (void)setupWindow {
    NSRect rect = NSMakeRect(0, 0, 1120, 780);
    NSWindowStyleMask mask = NSWindowStyleMaskTitled
        | NSWindowStyleMaskClosable
        | NSWindowStyleMaskMiniaturizable
        | NSWindowStyleMaskResizable
        | NSWindowStyleMaskFullSizeContentView;
    self.window = [[NSWindow alloc] initWithContentRect:rect
                                              styleMask:mask
                                                backing:NSBackingStoreBuffered
                                                  defer:NO];
    self.window.title = @"Loom Reader";
    self.window.titleVisibility = NSWindowTitleHidden;
    self.window.titlebarAppearsTransparent = YES;
    self.window.movableByWindowBackground = NO;
    self.window.minSize = NSMakeSize(640, 460);
    self.window.backgroundColor = [NSColor colorWithCalibratedRed:0.969 green:0.953 blue:0.922 alpha:1.0];
    self.window.delegate = self;
    [self.window center];
    [self.window setFrameAutosaveName:@"LoomReaderMainWindow"];

    WKWebViewConfiguration *config = [[WKWebViewConfiguration alloc] init];
    [config setURLSchemeHandler:[[LoomLocalAssetHandler alloc] init] forURLScheme:@"loom-local"];
    [config.userContentController addScriptMessageHandler:self name:@"loom"];

    self.webView = [[WKWebView alloc] initWithFrame:self.window.contentView.bounds configuration:config];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.navigationDelegate = self;
    [self.webView setValue:@NO forKey:@"drawsBackground"];
    [self.window.contentView addSubview:self.webView];

    NSURL *baseURL = [NSURL URLWithString:@"https://loom-reader.local/"];
    [self.webView loadHTMLString:(self.htmlContent ?: @"") baseURL:baseURL];
}

// Block all unexpected WebView navigations (prevents file://, javascript:, or remote hijacking).
- (void)webView:(WKWebView *)webView
decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction
decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    NSURL *url = navigationAction.request.URL;
    if (!url) {
        decisionHandler(WKNavigationActionPolicyCancel);
        return;
    }
    NSString *abs = url.absoluteString;
    if ([abs isEqualToString:@"https://loom-reader.local/"] || [abs isEqualToString:@"about:blank"]) {
        decisionHandler(WKNavigationActionPolicyAllow);
        return;
    }
    decisionHandler(WKNavigationActionPolicyCancel);
}

- (BOOL)windowShouldClose:(NSWindow *)sender {
    [self hideAndReturnFocus];
    return NO;
}

- (void)hideWindowAction:(id)sender {
    [self hideAndReturnFocus];
}

- (void)hideAndReturnFocus {
    [self.window orderOut:nil];
    [NSApp hide:nil];
}

- (void)bringToFront {
    [NSApp unhide:nil];
    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
}

- (void)evalJavaScript:(NSString *)script {
    if (!self.webView || !script) return;
    [self.webView evaluateJavaScript:script completionHandler:nil];
}

- (void)setWindowTitle:(NSString *)title {
    if (!self.window || !title) return;
    self.window.title = title;
}

- (void)userContentController:(WKUserContentController *)userContentController
      didReceiveScriptMessage:(WKScriptMessage *)message {
    // Only trust messages originating from our main reader document frame.
    if (!message.frameInfo.isMainFrame) return;
    NSURL *originURL = message.frameInfo.request.URL;
    if (originURL && ![originURL.host isEqualToString:@"loom-reader.local"]) return;

    if (![message.body isKindOfClass:[NSDictionary class]]) return;
    NSDictionary *body = (NSDictionary *)message.body;
    NSString *type = body[@"type"];
    if (![type isKindOfClass:[NSString class]]) return;

    if ([type isEqualToString:@"hideWindow"]) {
        [self hideAndReturnFocus];
        return;
    }
    if ([type isEqualToString:@"quitApp"]) {
        [NSApp terminate:nil];
        return;
    }
    if ([type isEqualToString:@"dragWindow"]) {
        NSEvent *ev = NSApp.currentEvent;
        if (ev) {
            [self.window performWindowDragWithEvent:ev];
        }
        return;
    }
    if ([type isEqualToString:@"zoomWindow"]) {
        [self.window zoom:nil];
        return;
    }
    if ([type isEqualToString:@"themeChanged"]) {
        NSString *theme = body[@"theme"];
        if ([theme isKindOfClass:[NSString class]] && [theme isEqualToString:@"dark"]) {
            self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
            self.window.backgroundColor = [NSColor colorWithCalibratedRed:0.118 green:0.118 blue:0.118 alpha:1.0];
        } else {
            self.window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameAqua];
            self.window.backgroundColor = [NSColor colorWithCalibratedRed:0.969 green:0.953 blue:0.922 alpha:1.0];
        }
        return;
    }
    if ([type isEqualToString:@"copy"]) {
        NSString *text = body[@"text"];
        if ([text isKindOfClass:[NSString class]]) {
            NSPasteboard *pb = [NSPasteboard generalPasteboard];
            [pb clearContents];
            [pb setString:text forType:NSPasteboardTypeString];
        }
        return;
    }
    if ([type isEqualToString:@"openExternal"]) {
        NSString *urlStr = body[@"url"];
        if ([urlStr isKindOfClass:[NSString class]]) {
            NSURL *url = [NSURL URLWithString:urlStr];
            NSString *scheme = url.scheme.lowercaseString;
            if (url && ([scheme isEqualToString:@"http"] || [scheme isEqualToString:@"https"])) {
                [[NSWorkspace sharedWorkspace] openURL:url];
            }
        }
        return;
    }

    // Forward ready / openFile / openLink / openWikilink to Rust
    if (g_js_callback != NULL) {
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:body options:0 error:nil];
        if (jsonData) {
            NSString *jsonStr = [[NSString alloc] initWithData:jsonData encoding:NSUTF8StringEncoding];
            if (jsonStr) {
                g_js_callback(jsonStr.UTF8String);
            }
        }
    }
}

@end

// MARK: - C FFI Surface called from Rust

void loom_reader_set_allowed_roots(const char *roots_newline_utf8) {
    if (!g_allowed_roots) {
        g_allowed_roots = [NSMutableArray array];
    }
    NSMutableArray<NSString *> *next = [NSMutableArray array];
    if (roots_newline_utf8) {
        NSString *raw = [NSString stringWithUTF8String:roots_newline_utf8];
        for (NSString *line in [raw componentsSeparatedByString:@"\n"]) {
            NSString *trimmed = [line stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
            NSString *canon = loomCanonicalPath(trimmed);
            if (canon && ![next containsObject:canon]) {
                [next addObject:canon];
            }
        }
    }
    @synchronized (g_allowed_roots) {
        [g_allowed_roots removeAllObjects];
        [g_allowed_roots addObjectsFromArray:next];
    }
}

void loom_reader_run(const char *html_utf8, LoomJsCallback on_js_message) {
    @autoreleasepool {
        if (!g_allowed_roots) {
            g_allowed_roots = [NSMutableArray array];
        }
        g_js_callback = on_js_message;
        NSApplication *app = [NSApplication sharedApplication];
        // Accessory policy avoids adding a separate Dock icon; window still focuses & receives Cmd shortcuts.
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        g_delegate = [[LoomReaderDelegate alloc] init];
        g_delegate.htmlContent = html_utf8 ? [NSString stringWithUTF8String:html_utf8] : @"";
        app.delegate = g_delegate;
        [app run];
    }
}

void loom_reader_eval_js(const char *js_utf8) {
    if (!js_utf8) return;
    NSString *script = [NSString stringWithUTF8String:js_utf8];
    if (!script) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_delegate evalJavaScript:script];
    });
}

void loom_reader_set_title(const char *title_utf8) {
    if (!title_utf8) return;
    NSString *title = [NSString stringWithUTF8String:title_utf8];
    if (!title) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_delegate setWindowTitle:title];
    });
}

void loom_reader_bring_to_front(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_delegate bringToFront];
    });
}

void loom_reader_quit(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp terminate:nil];
    });
}

int loom_reader_is_visible(void) {
    if (!g_delegate || !g_delegate.window) return 0;
    __block int visible = 0;
    if ([NSThread isMainThread]) {
        visible = g_delegate.window.isVisible ? 1 : 0;
    } else {
        dispatch_sync(dispatch_get_main_queue(), ^{
            visible = g_delegate.window.isVisible ? 1 : 0;
        });
    }
    return visible;
}
