//! `ackee package --target ios`: the Xcode project around the player built as a static
//! library (Phase 100A5).
//!
//! ```text
//! <out>/
//!   <name>.xcodeproj/project.pbxproj   one universal app target, iPhone and iPad
//!   <name>/main.m                      calls the library's `ackee_ios_main`
//!   <name>/Info.plist                  from `[ios]` and `[permissions]`
//!   <name>/LaunchScreen.storyboard     black, as the game's first frame
//!   <name>/Assets.xcassets             the app icon set, from `[package] app_icon`
//!   Game/                              the packaged game: pack, game.toml, notices
//!   lib/iphoneos/lib<name>_player.a    the player for devices,
//!   lib/iphonesimulator/...            and for the Simulator
//! ```
//!
//! Every file is written from the project's settings alone, the same each time, so the
//! project's files are checked against a recorded set (`tests/ios_project/`) and a second
//! package changes nothing Xcode has to reindex. The Xcode project does not build Rust: Ackee
//! builds the libraries first and the project links whichever is there for the SDK chosen.
//! Signing is Xcode's: `[ios] team` names the team, and Ackee never reads a certificate.

use std::path::Path;

use ackee_project::{IOS_MINIMUM, IosOrientation, Project};

/// The oldest iOS a C++ game runs on.
const IOS_MINIMUM_CPP: &str = "16.3";

/// What the generated project says about the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IosApp {
    /// The target, product and executable name: the project's name.
    pub name: String,
    /// The name under the icon on the home screen.
    pub display_name: String,
    pub bundle_id: String,
    pub version: String,
    pub build: String,
    /// `IPHONEOS_DEPLOYMENT_TARGET`.
    pub minimum: String,
    pub orientation: IosOrientation,
    pub team: Option<String>,
    /// `(Info.plist key, reason)` for each permission the game gave a reason for.
    pub permissions: Vec<(&'static str, String)>,
    /// `[ios] purchases`: whether the app has the App Store's shim, `AckeeStore.swift`.
    pub purchases: bool,
    /// `[platform.icloud]`: whether the app may use iCloud's key-value storage.
    pub icloud: bool,
    /// Whether `Assets.xcassets` has an `AppIcon` set.
    pub icon: bool,
    /// Linker flags for each SDK's library: its frameworks and system libraries.
    pub device_link: Vec<String>,
    pub simulator_link: Vec<String>,
}

impl IosApp {
    pub fn of(project: &Project) -> Result<Self, String> {
        let manifest = &project.manifest;
        let name = manifest.project.name.clone();
        let ios = &manifest.ios;
        let minimum = ios
            .deployment_target
            .clone()
            .unwrap_or_else(|| IOS_MINIMUM.to_owned());
        if version_below(&minimum, IOS_MINIMUM) {
            return Err(format!(
                "[ios] deployment_target {minimum} is older than iOS {IOS_MINIMUM}, the oldest \
                 Ackee builds for"
            ));
        }
        // The C++ SDK formats numbers with std::format, whose library half Apple ships from here
        // on; whatever runs iOS 16.0 can be updated to it.
        let minimum = match manifest.project.language {
            ackee_project::Language::Cpp if version_below(&minimum, IOS_MINIMUM_CPP) => {
                IOS_MINIMUM_CPP.to_owned()
            }
            _ => minimum,
        };
        let permissions = manifest
            .permissions
            .reasons()
            .into_iter()
            .filter_map(|(permission, reason)| Some((plist_key(permission)?, reason.to_owned())))
            .collect();
        Ok(Self {
            display_name: manifest
                .project
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| name.clone()),
            bundle_id: ios.bundle_id.clone().unwrap_or_else(|| {
                format!("com.example.{}", crate::mac_app::bundle_id_part(&name))
            }),
            version: ios.version.clone().unwrap_or_else(|| "1.0".into()),
            build: ios.build.clone().unwrap_or_else(|| "1".into()),
            minimum,
            orientation: ios.orientation,
            team: ios.team.clone(),
            purchases: ios.purchases,
            icloud: manifest.platform.icloud.is_some(),
            permissions,
            icon: manifest.package.app_icon.is_some(),
            device_link: Vec::new(),
            simulator_link: Vec::new(),
            name,
        })
    }

    pub fn has_placeholder_id(&self) -> bool {
        self.bundle_id.starts_with("com.example.")
    }
}

/// The Info.plist key a permission's reason goes under; notifications need none.
fn plist_key(permission: &str) -> Option<&'static str> {
    match permission {
        "microphone" => Some("NSMicrophoneUsageDescription"),
        "camera" => Some("NSCameraUsageDescription"),
        _ => None,
    }
}

/// Whether dotted version `a` is older than `b`.
fn version_below(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u32> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (mut a, mut b) = (parts(a), parts(b));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a < b
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The orientations Info.plist allows, for iPhone and for iPad.
fn orientations(orientation: IosOrientation) -> (Vec<&'static str>, Vec<&'static str>) {
    const PORTRAIT: &str = "UIInterfaceOrientationPortrait";
    const UPSIDE_DOWN: &str = "UIInterfaceOrientationPortraitUpsideDown";
    const LEFT: &str = "UIInterfaceOrientationLandscapeLeft";
    const RIGHT: &str = "UIInterfaceOrientationLandscapeRight";
    match orientation {
        // An iPhone with a notch does not turn upside down; an iPad turns every way.
        IosOrientation::Any => (
            vec![PORTRAIT, LEFT, RIGHT],
            vec![PORTRAIT, UPSIDE_DOWN, LEFT, RIGHT],
        ),
        IosOrientation::Portrait => (vec![PORTRAIT], vec![PORTRAIT, UPSIDE_DOWN]),
        IosOrientation::Landscape => (vec![LEFT, RIGHT], vec![LEFT, RIGHT]),
    }
}

/// `Info.plist`. Xcode fills the `$(...)` values from the target's build settings.
pub fn info_plist(app: &IosApp) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let string = |out: &mut String, key: &str, value: &str| {
        out.push_str(&format!(
            "\t<key>{key}</key>\n\t<string>{}</string>\n",
            escape(value)
        ));
    };
    let boolean = |out: &mut String, key: &str, value: bool| {
        out.push_str(&format!(
            "\t<key>{key}</key>\n\t<{}/>\n",
            if value { "true" } else { "false" }
        ));
    };
    let array = |out: &mut String, key: &str, values: &[&str]| {
        out.push_str(&format!("\t<key>{key}</key>\n\t<array>\n"));
        for value in values {
            out.push_str(&format!("\t\t<string>{value}</string>\n"));
        }
        out.push_str("\t</array>\n");
    };
    string(&mut out, "CFBundleDevelopmentRegion", "en");
    string(&mut out, "CFBundleDisplayName", &app.display_name);
    string(&mut out, "CFBundleExecutable", "$(EXECUTABLE_NAME)");
    string(
        &mut out,
        "CFBundleIdentifier",
        "$(PRODUCT_BUNDLE_IDENTIFIER)",
    );
    string(&mut out, "CFBundleInfoDictionaryVersion", "6.0");
    string(&mut out, "CFBundleName", "$(PRODUCT_NAME)");
    string(&mut out, "CFBundlePackageType", "APPL");
    string(&mut out, "CFBundleShortVersionString", &app.version);
    string(&mut out, "CFBundleVersion", &app.build);
    // Game controllers drive the game, not the system's UI, while it runs.
    boolean(&mut out, "GCSupportsControllerUserInteraction", true);
    boolean(&mut out, "LSRequiresIPhoneOS", true);
    for (key, reason) in &app.permissions {
        string(&mut out, key, reason);
    }
    // One scene, whose delegate `main.m` writes: UIKit ends an app built with the iOS 27 SDK
    // that has none.
    out.push_str(
        "\t<key>UIApplicationSceneManifest</key>\n\t<dict>\n\
         \t\t<key>UIApplicationSupportsMultipleScenes</key>\n\t\t<false/>\n\
         \t\t<key>UISceneConfigurations</key>\n\t\t<dict>\n\
         \t\t\t<key>UIWindowSceneSessionRoleApplication</key>\n\t\t\t<array>\n\
         \t\t\t\t<dict>\n\
         \t\t\t\t\t<key>UISceneConfigurationName</key>\n\t\t\t\t\t<string>Default</string>\n\
         \t\t\t\t\t<key>UISceneDelegateClassName</key>\n\t\t\t\t\t<string>AckeeSceneDelegate</string>\n\
         \t\t\t\t</dict>\n\
         \t\t\t</array>\n\
         \t\t</dict>\n\
         \t</dict>\n",
    );
    // A pointer or trackpad on an iPad arrives as pointer events, not as touches.
    boolean(&mut out, "UIApplicationSupportsIndirectInputEvents", true);
    string(&mut out, "UILaunchStoryboardName", "LaunchScreen");
    array(
        &mut out,
        "UIRequiredDeviceCapabilities",
        &["arm64", "metal"],
    );
    boolean(&mut out, "UIStatusBarHidden", true);
    let (phone, pad) = orientations(app.orientation);
    array(&mut out, "UISupportedInterfaceOrientations", &phone);
    array(&mut out, "UISupportedInterfaceOrientations~ipad", &pad);
    out.push_str("</dict>\n</plist>\n");
    out
}

/// `main.m`: hands the process to the player, whose event loop runs `UIApplicationMain`.
///
/// It also gives the app a scene, which UIKit requires of an app built with the iOS 27 SDK
/// (it ends one without). winit, the player's window layer, makes its `UIWindow` itself, before
/// any scene exists: `main` wraps `-[UIWindow makeKeyAndVisible]` so that a window shown with no
/// scene waits, and the scene delegate moves the waiting windows onto the scene when it
/// connects. Windows shown after that join the scene at once.
/// `purchases` is whether the app has the store shim, which registers itself first.
pub fn main_m(purchases: bool) -> String {
    let plain = r#"// Generated by `ackee package --target ios`. Do not edit.

#import <UIKit/UIKit.h>
#import <objc/runtime.h>

extern int ackee_ios_main(void);

static NSMutableArray<UIWindow *> *AckeeWaitingWindows;
static UIWindowScene *AckeeScene;
static void (*AckeeShowWindow)(id, SEL);

// Puts a window on the scene, the size of the scene: winit sized it, and its view (and the
// game's drawing with it), for the screen it saw before there was a scene.
static void AckeeAttach(UIWindow *window) {
    window.windowScene = AckeeScene;
    window.frame = AckeeScene.coordinateSpace.bounds;
    // A window made before its scene keeps the safe area of the way up it was made (portrait)
    // until its controller is set again on the scene; then the notch and the home indicator
    // are where the scene is turned.
    UIViewController *controller = window.rootViewController;
    window.rootViewController = nil;
    window.rootViewController = controller;
    UIView *view = window.rootViewController.view;
    view.frame = window.bounds;
    [view setNeedsLayout];
}

static void AckeeMakeKeyAndVisible(UIWindow *self, SEL _cmd) {
    if (self.windowScene == nil) {
        if (AckeeScene != nil) {
            AckeeAttach(self);
        } else if (![AckeeWaitingWindows containsObject:self]) {
            [AckeeWaitingWindows addObject:self];
        }
    }
    AckeeShowWindow(self, _cmd);
}

// The on-screen keyboard's text, an IME's composition included (Phase 100A17). winit's view
// takes committed text only; this one adopts UITextInput, so the keyboard hands it what an
// input method is composing (marked text) as well. Its document is only that composition:
// committed text goes to the game at once. The engine asks for it through the function
// `main` registers, and falls back to winit's keyboard in a build without this file's.
typedef void (*AckeeTextCommitFn)(const char *utf8);
typedef void (*AckeeTextMarkedFn)(const char *utf8, long caretStart, long caretEnd);
typedef void (*AckeeTextKeyFn)(int key);
typedef bool (*AckeeTextCaptureFn)(bool on, AckeeTextCommitFn commit, AckeeTextMarkedFn marked,
                                   AckeeTextKeyFn key);
extern void ackee_ios_register_text_input(AckeeTextCaptureFn capture);

static AckeeTextCommitFn AckeeCommit;
static AckeeTextMarkedFn AckeeMarked;
static AckeeTextKeyFn AckeeKey;

// The keys the text view sends as keys rather than text: Backspace and Return.
enum { AckeeKeyBackspace = 0, AckeeKeyReturn = 1 };

@interface AckeeTextPosition : UITextPosition
@property (nonatomic) NSInteger offset;
@end

@implementation AckeeTextPosition
+ (instancetype)at:(NSInteger)offset {
    AckeeTextPosition *position = [[self alloc] init];
    position.offset = offset;
    return position;
}
@end

@interface AckeeTextRange : UITextRange
@property (nonatomic) NSRange range;
@end

@implementation AckeeTextRange
+ (instancetype)with:(NSRange)range {
    AckeeTextRange *made = [[self alloc] init];
    made.range = range;
    return made;
}
- (UITextPosition *)start {
    return [AckeeTextPosition at:(NSInteger)self.range.location];
}
- (UITextPosition *)end {
    return [AckeeTextPosition at:(NSInteger)NSMaxRange(self.range)];
}
- (BOOL)isEmpty {
    return self.range.length == 0;
}
@end

@interface AckeeTextView : UIView <UITextInput>
@property (nonatomic, strong) NSMutableString *composing;
@property (nonatomic) NSRange selection;
@property (nonatomic, weak) id<UITextInputDelegate> inputDelegate;
@property (nonatomic, copy) NSDictionary<NSAttributedStringKey, id> *markedTextStyle;
@end

@implementation AckeeTextView {
    UITextInputStringTokenizer *_tokenizer;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    _composing = [NSMutableString string];
    _tokenizer = [[UITextInputStringTokenizer alloc] initWithTextInput:self];
    return self;
}

- (BOOL)canBecomeFirstResponder {
    return YES;
}

// No autocorrection or spelling: the game's field is not a document the system can see.
- (UITextAutocorrectionType)autocorrectionType {
    return UITextAutocorrectionTypeNo;
}
- (UITextSpellCheckingType)spellCheckingType {
    return UITextSpellCheckingTypeNo;
}

- (id<UITextInputTokenizer>)tokenizer {
    return _tokenizer;
}

// Tells the game what is being composed, the caret as a range of UTF-16 offsets into it.
- (void)sendComposition {
    if (AckeeMarked != NULL) {
        AckeeMarked(self.composing.UTF8String, (long)self.selection.location,
                    (long)NSMaxRange(self.selection));
    }
}

- (void)clearComposition {
    [self.composing setString:@""];
    self.selection = NSMakeRange(0, 0);
}

// Backspace always reaches the game: the field's own text is the game's.
- (BOOL)hasText {
    return YES;
}

- (void)insertText:(NSString *)text {
    [self clearComposition];
    if ([text isEqualToString:@"\n"]) {
        if (AckeeKey != NULL) {
            AckeeKey(AckeeKeyReturn);
        }
    } else if (AckeeCommit != NULL) {
        AckeeCommit(text.UTF8String);
    }
}

- (void)deleteBackward {
    if (self.composing.length > 0) {
        NSRange last = [self.composing rangeOfComposedCharacterSequenceAtIndex:self.composing.length - 1];
        [self.composing deleteCharactersInRange:last];
        self.selection = NSMakeRange(self.composing.length, 0);
        [self sendComposition];
    } else if (AckeeKey != NULL) {
        AckeeKey(AckeeKeyBackspace);
    }
}

- (void)setMarkedText:(NSString *)markedText selectedRange:(NSRange)selectedRange {
    [self.composing setString:markedText ?: @""];
    NSUInteger length = self.composing.length;
    NSUInteger start = MIN(selectedRange.location, length);
    self.selection = NSMakeRange(start, MIN(selectedRange.length, length - start));
    [self sendComposition];
}

- (void)unmarkText {
    NSString *composed = [self.composing copy];
    [self clearComposition];
    if (composed.length > 0 && AckeeCommit != NULL) {
        AckeeCommit(composed.UTF8String);
    }
}

// The document: the composition.
- (NSRange)clamp:(NSRange)range {
    NSUInteger length = self.composing.length;
    NSUInteger start = MIN(range.location, length);
    return NSMakeRange(start, MIN(range.length, length - start));
}

- (NSString *)textInRange:(UITextRange *)range {
    return [self.composing substringWithRange:[self clamp:((AckeeTextRange *)range).range]];
}

- (void)replaceRange:(UITextRange *)range withText:(NSString *)text {
    if (self.composing.length == 0) {
        [self insertText:text];
        return;
    }
    [self.composing replaceCharactersInRange:[self clamp:((AckeeTextRange *)range).range]
                                  withString:text];
    self.selection = NSMakeRange(self.composing.length, 0);
    [self sendComposition];
}

- (UITextRange *)selectedTextRange {
    return [AckeeTextRange with:self.selection];
}

- (void)setSelectedTextRange:(UITextRange *)selectedTextRange {
    self.selection = [self clamp:((AckeeTextRange *)selectedTextRange).range];
}

- (UITextRange *)markedTextRange {
    return self.composing.length > 0 ? [AckeeTextRange with:NSMakeRange(0, self.composing.length)]
                                     : nil;
}

- (UITextPosition *)beginningOfDocument {
    return [AckeeTextPosition at:0];
}

- (UITextPosition *)endOfDocument {
    return [AckeeTextPosition at:(NSInteger)self.composing.length];
}

- (UITextRange *)textRangeFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to {
    NSInteger a = ((AckeeTextPosition *)from).offset, b = ((AckeeTextPosition *)to).offset;
    return [AckeeTextRange with:NSMakeRange((NSUInteger)MIN(a, b), (NSUInteger)labs(b - a))];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position offset:(NSInteger)offset {
    NSInteger at = ((AckeeTextPosition *)position).offset + offset;
    if (at < 0 || at > (NSInteger)self.composing.length) {
        return nil;
    }
    return [AckeeTextPosition at:at];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)position
                             inDirection:(UITextLayoutDirection)direction
                                  offset:(NSInteger)offset {
    BOOL back = direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp;
    return [self positionFromPosition:position offset:back ? -offset : offset];
}

- (NSComparisonResult)comparePosition:(UITextPosition *)position toPosition:(UITextPosition *)other {
    NSInteger a = ((AckeeTextPosition *)position).offset, b = ((AckeeTextPosition *)other).offset;
    return a < b ? NSOrderedAscending : (a > b ? NSOrderedDescending : NSOrderedSame);
}

- (NSInteger)offsetFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to {
    return ((AckeeTextPosition *)to).offset - ((AckeeTextPosition *)from).offset;
}

- (UITextPosition *)positionWithinRange:(UITextRange *)range
                    farthestInDirection:(UITextLayoutDirection)direction {
    BOOL back = direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp;
    return back ? range.start : range.end;
}

- (UITextRange *)characterRangeByExtendingPosition:(UITextPosition *)position
                                       inDirection:(UITextLayoutDirection)direction {
    BOOL back = direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionUp;
    return back ? [self textRangeFromPosition:self.beginningOfDocument toPosition:position]
                : [self textRangeFromPosition:position toPosition:self.endOfDocument];
}

- (NSWritingDirection)baseWritingDirectionForPosition:(UITextPosition *)position
                                          inDirection:(UITextStorageDirection)direction {
    return NSWritingDirectionNatural;
}

- (void)setBaseWritingDirection:(NSWritingDirection)writingDirection forRange:(UITextRange *)range {
}

// The game draws the field; the system's candidates go where the view is, at the caret's
// place the engine does not report here.
- (CGRect)firstRectForRange:(UITextRange *)range {
    return self.bounds;
}

- (CGRect)caretRectForPosition:(UITextPosition *)position {
    return CGRectMake(0, 0, 1, self.bounds.size.height);
}

- (NSArray<UITextSelectionRect *> *)selectionRectsForRange:(UITextRange *)range {
    return @[];
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point {
    return self.endOfDocument;
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point withinRange:(UITextRange *)range {
    return range.end;
}

- (UITextRange *)characterRangeAtPoint:(CGPoint)point {
    return nil;
}
@end

static AckeeTextView *AckeeText;

// Shows the keyboard, or takes it away, with the engine's functions to hand it what it types.
static bool AckeeTextCapture(bool on, AckeeTextCommitFn commit, AckeeTextMarkedFn marked,
                             AckeeTextKeyFn key) {
    AckeeCommit = commit;
    AckeeMarked = marked;
    AckeeKey = key;
    UIWindow *window = nil;
    for (UIWindow *candidate in AckeeScene.windows) {
        if (candidate.isKeyWindow || window == nil) {
            window = candidate;
        }
    }
    if (window == nil) {
        return false;
    }
    if (AckeeText == nil) {
        AckeeText = [[AckeeTextView alloc] initWithFrame:CGRectMake(0, 0, 1, 1)];
        AckeeText.hidden = YES;
    }
    if (on) {
        if (AckeeText.superview != window) {
            [window addSubview:AckeeText];
        }
        AckeeText.hidden = NO;
        return [AckeeText becomeFirstResponder];
    }
    // A field that lets go mid-composition drops what was being composed, as a desktop IME
    // that is turned off does.
    [AckeeText clearComposition];
    [AckeeText sendComposition];
    [AckeeText resignFirstResponder];
    AckeeText.hidden = YES;
    return true;
}

@interface AckeeSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property (strong, nonatomic) UIWindow *window;
@end

@implementation AckeeSceneDelegate
- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)connectionOptions {
    if (![scene isKindOfClass:[UIWindowScene class]]) {
        return;
    }
    AckeeScene = (UIWindowScene *)scene;
    for (UIWindow *window in AckeeWaitingWindows) {
        AckeeAttach(window);
        [window makeKeyAndVisible];
        self.window = window;
    }
    [AckeeWaitingWindows removeAllObjects];
}
@end

int main(int argc, char *argv[]) {
    (void)argc;
    (void)argv;
    @autoreleasepool {
        AckeeWaitingWindows = [NSMutableArray array];
        Method show = class_getInstanceMethod([UIWindow class], @selector(makeKeyAndVisible));
        AckeeShowWindow = (void (*)(id, SEL))method_setImplementation(
            show, (IMP)AckeeMakeKeyAndVisible);
    }
    ackee_ios_register_text_input(AckeeTextCapture);
    return ackee_ios_main();
}
"#;
    if !purchases {
        return plain.to_owned();
    }
    plain
        .replace(
            "extern int ackee_ios_main(void);\n",
            "extern int ackee_ios_main(void);\nextern void ackee_store_start(void);\n",
        )
        .replace(
            "    return ackee_ios_main();\n",
            "    ackee_store_start();\n    return ackee_ios_main();\n",
        )
}

/// The store shim's files in an app that sells (Phase 100A25): StoreKit 2, which is Swift's, and
/// the player's two functions it calls (`ackee_platform_services::storekit`).
const STORE_SWIFT: &str = "AckeeStore.swift";
const STORE_HEADER: &str = "AckeeStore.h";
const STORE_SHIM: &str = include_str!("ios_store/AckeeStore.swift");
const STORE_SHIM_HEADER: &str = include_str!("ios_store/AckeeStore.h");

/// What an app with `[platform.icloud]` is signed for: iCloud's key-value storage, its own.
const ENTITLEMENTS: &str = "Game.entitlements";
const ICLOUD_ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>com.apple.developer.ubiquity-kvstore-identifier</key>
	<string>$(TeamIdentifierPrefix)$(CFBundleIdentifier)</string>
</dict>
</plist>
"#;

/// `LaunchScreen.storyboard`: a black screen, which the game's first frame replaces.
pub fn launch_screen() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<document type="com.apple.InterfaceBuilder3.CocoaTouch.Storyboard.XIB" version="3.0" toolsVersion="23727" targetRuntime="iOS.CocoaTouch" propertyAccessControl="none" useAutolayout="YES" launchScreen="YES" useTraitCollections="YES" useSafeAreas="YES" colorMatched="YES" initialViewController="Ack-LS-001">
    <dependencies>
        <plugIn identifier="com.apple.InterfaceBuilder.IBCocoaTouchPlugin" version="23721"/>
        <capability name="Safe area layout guides" minToolsVersion="9.0"/>
        <capability name="documents saved in the Xcode 8 format" minToolsVersion="8.0"/>
    </dependencies>
    <scenes>
        <scene sceneID="Ack-SC-001">
            <objects>
                <viewController id="Ack-LS-001" sceneMemberID="viewController">
                    <view key="view" contentMode="scaleToFill" id="Ack-VW-001">
                        <rect key="frame" x="0.0" y="0.0" width="390" height="844"/>
                        <autoresizingMask key="autoresizingMask" widthSizable="YES" heightSizable="YES"/>
                        <viewLayoutGuide key="safeArea" id="Ack-SA-001"/>
                        <color key="backgroundColor" red="0.0" green="0.0" blue="0.0" alpha="1" colorSpace="custom" customColorSpace="sRGB"/>
                    </view>
                </viewController>
                <placeholder placeholderIdentifier="IBFirstResponder" id="Ack-FR-001" userLabel="First Responder" sceneMemberID="firstResponder"/>
            </objects>
        </scene>
    </scenes>
</document>
"#
}

/// `Assets.xcassets/Contents.json`.
const ASSETS_CONTENTS: &str =
    "{\n  \"info\" : {\n    \"author\" : \"ackee\",\n    \"version\" : 1\n  }\n}\n";

/// A stable object id for the project file: 24 hex digits from the object's role, so the same
/// game gives the same file.
fn object_id(role: &str) -> String {
    let fnv = |seed: u64| {
        role.bytes().fold(seed, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    };
    let (a, b) = (fnv(0xcbf2_9ce4_8422_2325), fnv(0x84222325_cbf29ce4));
    format!("{:016X}{:08X}", a, b >> 32)
}

/// A value as the project file writes it: bare when it is a plain word, quoted otherwise.
fn value(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '$'))
        && !text.contains("$(");
    if plain {
        text.to_owned()
    } else {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn list(values: &[String]) -> String {
    let mut out = String::from("(\n");
    for v in values {
        out.push_str(&format!("\t\t\t\t\t{},\n", value(v)));
    }
    out.push_str("\t\t\t\t)");
    out
}

/// The flags that link one SDK's library and what it needs.
fn link_flags(app: &IosApp, sdk: &str, needs: &[String]) -> Vec<String> {
    let mut flags = vec![format!("$(PROJECT_DIR)/lib/{sdk}/lib{}_player.a", app.name)];
    // Nothing found yet (the SDK's library was not built): the frameworks any player needs.
    let fallback: Vec<String> = [
        "-framework",
        "UIKit",
        "-framework",
        "Metal",
        "-framework",
        "QuartzCore",
        "-framework",
        "Foundation",
        "-framework",
        "AudioToolbox",
        "-framework",
        "AVFoundation",
        "-framework",
        "CoreAudio",
        "-framework",
        "GameController",
        "-lc++",
        "-lobjc",
    ]
    .map(str::to_owned)
    .to_vec();
    flags.extend(if needs.is_empty() {
        fallback
    } else {
        needs.to_vec()
    });
    flags
}

/// `project.pbxproj`.
pub fn pbxproj(app: &IosApp) -> String {
    let name = &app.name;
    let id = |role: &str| object_id(&format!("{name}/{role}"));
    let (project, target, product, main_group, products_group, app_group) = (
        id("project"),
        id("target"),
        id("product"),
        id("group/main"),
        id("group/products"),
        id("group/app"),
    );
    let mut files = vec![
        ("main.m", "sourcecode.c.objc", "<group>", true),
        ("Info.plist", "text.plist.xml", "<group>", false),
        (
            "LaunchScreen.storyboard",
            "file.storyboard",
            "<group>",
            true,
        ),
        ("Assets.xcassets", "folder.assetcatalog", "<group>", true),
    ];
    let mut sources = vec!["main.m"];
    if app.purchases {
        files.push((STORE_SWIFT, "sourcecode.swift", "<group>", true));
        files.push((STORE_HEADER, "sourcecode.c.h", "<group>", false));
        sources.push(STORE_SWIFT);
    }
    let files = files;
    let mut out = String::from(
        "// !$*UTF8*$!\n{\n\tarchiveVersion = 1;\n\tclasses = {\n\t};\n\tobjectVersion = 77;\n\tobjects = {\n",
    );

    out.push_str("\n/* Begin PBXBuildFile section */\n");
    for &(file, _, _, built) in &files {
        if built {
            out.push_str(&format!(
                "\t\t{} /* {file} */ = {{isa = PBXBuildFile; fileRef = {} /* {file} */; }};\n",
                id(&format!("build/{file}")),
                id(&format!("file/{file}"))
            ));
        }
    }
    out.push_str(&format!(
        "\t\t{} /* Game */ = {{isa = PBXBuildFile; fileRef = {} /* Game */; }};\n",
        id("build/Game"),
        id("file/Game")
    ));
    out.push_str("/* End PBXBuildFile section */\n");

    out.push_str("\n/* Begin PBXFileReference section */\n");
    out.push_str(&format!(
        "\t\t{product} /* {name}.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = {}; sourceTree = BUILT_PRODUCTS_DIR; }};\n",
        value(&format!("{name}.app"))
    ));
    for &(file, kind, tree, _) in &files {
        out.push_str(&format!(
            "\t\t{} /* {file} */ = {{isa = PBXFileReference; lastKnownFileType = {kind}; path = {}; sourceTree = {}; }};\n",
            id(&format!("file/{file}")),
            value(file),
            value(tree)
        ));
    }
    // The packaged game, copied into the app as a folder.
    out.push_str(&format!(
        "\t\t{} /* Game */ = {{isa = PBXFileReference; lastKnownFileType = folder; path = Game; sourceTree = \"<group>\"; }};\n",
        id("file/Game")
    ));
    out.push_str("/* End PBXFileReference section */\n");

    out.push_str("\n/* Begin PBXFrameworksBuildPhase section */\n");
    out.push_str(&format!(
        "\t\t{} /* Frameworks */ = {{\n\t\t\tisa = PBXFrameworksBuildPhase;\n\t\t\tbuildActionMask = 2147483647;\n\t\t\tfiles = (\n\t\t\t);\n\t\t\trunOnlyForDeploymentPostprocessing = 0;\n\t\t}};\n",
        id("phase/frameworks")
    ));
    out.push_str("/* End PBXFrameworksBuildPhase section */\n");

    out.push_str("\n/* Begin PBXGroup section */\n");
    let group = |out: &mut String,
                 group_id: &str,
                 comment: &str,
                 children: &[(String, &str)],
                 path: Option<&str>| {
        out.push_str(&format!(
            "\t\t{group_id}{} = {{\n\t\t\tisa = PBXGroup;\n\t\t\tchildren = (\n",
            if comment.is_empty() {
                String::new()
            } else {
                format!(" /* {comment} */")
            }
        ));
        for (child, label) in children {
            out.push_str(&format!("\t\t\t\t{child} /* {label} */,\n"));
        }
        out.push_str("\t\t\t);\n");
        if let Some(path) = path {
            out.push_str(&format!("\t\t\tpath = {};\n", value(path)));
        }
        out.push_str("\t\t\tsourceTree = \"<group>\";\n\t\t};\n");
    };
    group(
        &mut out,
        &main_group,
        "",
        &[
            (app_group.clone(), name.as_str()),
            (id("file/Game"), "Game"),
            (products_group.clone(), "Products"),
        ],
        None,
    );
    group(
        &mut out,
        &app_group,
        name,
        &files
            .iter()
            .map(|&(file, ..)| (id(&format!("file/{file}")), file))
            .collect::<Vec<_>>(),
        Some(name),
    );
    out.push_str(&format!(
        "\t\t{products_group} /* Products */ = {{\n\t\t\tisa = PBXGroup;\n\t\t\tchildren = (\n\t\t\t\t{product} /* {name}.app */,\n\t\t\t);\n\t\t\tname = Products;\n\t\t\tsourceTree = \"<group>\";\n\t\t}};\n"
    ));
    out.push_str("/* End PBXGroup section */\n");

    let target_configs = id("configlist/target");
    let project_configs = id("configlist/project");
    out.push_str("\n/* Begin PBXNativeTarget section */\n");
    out.push_str(&format!(
        "\t\t{target} /* {name} */ = {{\n\t\t\tisa = PBXNativeTarget;\n\t\t\tbuildConfigurationList = {target_configs};\n\t\t\tbuildPhases = (\n\t\t\t\t{} /* Sources */,\n\t\t\t\t{} /* Frameworks */,\n\t\t\t\t{} /* Resources */,\n\t\t\t);\n\t\t\tbuildRules = (\n\t\t\t);\n\t\t\tdependencies = (\n\t\t\t);\n\t\t\tname = {n};\n\t\t\tproductName = {n};\n\t\t\tproductReference = {product} /* {name}.app */;\n\t\t\tproductType = \"com.apple.product-type.application\";\n\t\t}};\n",
        id("phase/sources"),
        id("phase/frameworks"),
        id("phase/resources"),
        n = value(name),
    ));
    out.push_str("/* End PBXNativeTarget section */\n");

    out.push_str("\n/* Begin PBXProject section */\n");
    out.push_str(&format!(
        "\t\t{project} /* Project object */ = {{\n\t\t\tisa = PBXProject;\n\t\t\tattributes = {{\n\t\t\t\tBuildIndependentTargetsInParallel = 1;\n\t\t\t\tLastUpgradeCheck = 2600;\n\t\t\t}};\n\t\t\tbuildConfigurationList = {project_configs};\n\t\t\tdevelopmentRegion = en;\n\t\t\thasScannedForEncodings = 0;\n\t\t\tknownRegions = (\n\t\t\t\ten,\n\t\t\t\tBase,\n\t\t\t);\n\t\t\tmainGroup = {main_group};\n\t\t\tminimizedProjectReferenceProxies = 1;\n\t\t\tpreferredProjectObjectVersion = 77;\n\t\t\tproductRefGroup = {products_group} /* Products */;\n\t\t\tprojectDirPath = \"\";\n\t\t\tprojectRoot = \"\";\n\t\t\ttargets = (\n\t\t\t\t{target} /* {name} */,\n\t\t\t);\n\t\t}};\n"
    ));
    out.push_str("/* End PBXProject section */\n");

    out.push_str("\n/* Begin PBXResourcesBuildPhase section */\n");
    out.push_str(&format!(
        "\t\t{} /* Resources */ = {{\n\t\t\tisa = PBXResourcesBuildPhase;\n\t\t\tbuildActionMask = 2147483647;\n\t\t\tfiles = (\n",
        id("phase/resources")
    ));
    for file in ["LaunchScreen.storyboard", "Assets.xcassets", "Game"] {
        out.push_str(&format!(
            "\t\t\t\t{} /* {file} */,\n",
            id(&format!("build/{file}"))
        ));
    }
    out.push_str("\t\t\t);\n\t\t\trunOnlyForDeploymentPostprocessing = 0;\n\t\t};\n");
    out.push_str("/* End PBXResourcesBuildPhase section */\n");

    out.push_str("\n/* Begin PBXSourcesBuildPhase section */\n");
    out.push_str(&format!(
        "\t\t{} /* Sources */ = {{\n\t\t\tisa = PBXSourcesBuildPhase;\n\t\t\tbuildActionMask = 2147483647;\n\t\t\tfiles = (\n",
        id("phase/sources"),
    ));
    for file in sources {
        out.push_str(&format!(
            "\t\t\t\t{} /* {file} */,\n",
            id(&format!("build/{file}"))
        ));
    }
    out.push_str("\t\t\t);\n\t\t\trunOnlyForDeploymentPostprocessing = 0;\n\t\t};\n");
    out.push_str("/* End PBXSourcesBuildPhase section */\n");

    out.push_str("\n/* Begin XCBuildConfiguration section */\n");
    let settings = |out: &mut String, config_id: &str, config: &str, pairs: &[(String, String)]| {
        out.push_str(&format!(
            "\t\t{config_id} /* {config} */ = {{\n\t\t\tisa = XCBuildConfiguration;\n\t\t\tbuildSettings = {{\n"
        ));
        for (key, v) in pairs {
            out.push_str(&format!("\t\t\t\t{key} = {v};\n"));
        }
        out.push_str(&format!("\t\t\t}};\n\t\t\tname = {config};\n\t\t}};\n"));
    };
    for config in ["Debug", "Release"] {
        let debug = config == "Debug";
        let mut pairs: Vec<(String, String)> = vec![
            ("ALWAYS_SEARCH_USER_PATHS".into(), "NO".into()),
            ("CLANG_CXX_LANGUAGE_STANDARD".into(), value("c++20")),
            ("CLANG_ENABLE_OBJC_ARC".into(), "YES".into()),
            (
                "DEBUG_INFORMATION_FORMAT".into(),
                value(if debug { "dwarf" } else { "dwarf-with-dsym" }),
            ),
            ("IPHONEOS_DEPLOYMENT_TARGET".into(), value(&app.minimum)),
            (
                "ONLY_ACTIVE_ARCH".into(),
                if debug { "YES" } else { "NO" }.into(),
            ),
            ("SDKROOT".into(), "iphoneos".into()),
        ];
        if !debug {
            pairs.push(("VALIDATE_PRODUCT".into(), "YES".into()));
        }
        settings(
            &mut out,
            &id(&format!("config/project/{config}")),
            config,
            &pairs,
        );
    }
    for config in ["Debug", "Release"] {
        let mut pairs: Vec<(String, String)> = Vec::new();
        if app.icon {
            pairs.push((
                "ASSETCATALOG_COMPILER_APPICON_NAME".into(),
                "AppIcon".into(),
            ));
        }
        if app.icloud {
            pairs.push((
                "CODE_SIGN_ENTITLEMENTS".into(),
                value(&format!("{name}/{ENTITLEMENTS}")),
            ));
        }
        pairs.push(("CODE_SIGN_STYLE".into(), "Automatic".into()));
        pairs.push(("CURRENT_PROJECT_VERSION".into(), value(&app.build)));
        if let Some(team) = &app.team {
            pairs.push(("DEVELOPMENT_TEAM".into(), value(team)));
        }
        // The libraries are built for Apple silicon only.
        pairs.push((
            "\"EXCLUDED_ARCHS[sdk=iphonesimulator*]\"".into(),
            "x86_64".into(),
        ));
        pairs.push(("GENERATE_INFOPLIST_FILE".into(), "NO".into()));
        pairs.push((
            "INFOPLIST_FILE".into(),
            value(&format!("{name}/Info.plist")),
        ));
        pairs.push(("IPHONEOS_DEPLOYMENT_TARGET".into(), value(&app.minimum)));
        pairs.push(("MARKETING_VERSION".into(), value(&app.version)));
        pairs.push((
            "\"OTHER_LDFLAGS[sdk=iphoneos*]\"".into(),
            list(&link_flags(app, "iphoneos", &app.device_link)),
        ));
        pairs.push((
            "\"OTHER_LDFLAGS[sdk=iphonesimulator*]\"".into(),
            list(&link_flags(app, "iphonesimulator", &app.simulator_link)),
        ));
        pairs.push(("PRODUCT_BUNDLE_IDENTIFIER".into(), value(&app.bundle_id)));
        pairs.push(("PRODUCT_NAME".into(), value("$(TARGET_NAME)")));
        pairs.push((
            "SUPPORTED_PLATFORMS".into(),
            value("iphoneos iphonesimulator"),
        ));
        pairs.push(("SUPPORTS_MACCATALYST".into(), "NO".into()));
        if app.purchases {
            pairs.push((
                "SWIFT_OBJC_BRIDGING_HEADER".into(),
                value(&format!("{name}/{STORE_HEADER}")),
            ));
            pairs.push(("SWIFT_VERSION".into(), "5.0".into()));
        }
        // One app for iPhone (1) and iPad (2).
        pairs.push(("TARGETED_DEVICE_FAMILY".into(), value("1,2")));
        settings(
            &mut out,
            &id(&format!("config/target/{config}")),
            config,
            &pairs,
        );
    }
    out.push_str("/* End XCBuildConfiguration section */\n");

    out.push_str("\n/* Begin XCConfigurationList section */\n");
    for (list_id, owner, kind) in [
        (&project_configs, "PBXProject", "project"),
        (&target_configs, "PBXNativeTarget", "target"),
    ] {
        out.push_str(&format!(
            "\t\t{list_id} /* Build configuration list for {owner} \"{name}\" */ = {{\n\t\t\tisa = XCConfigurationList;\n\t\t\tbuildConfigurations = (\n\t\t\t\t{} /* Debug */,\n\t\t\t\t{} /* Release */,\n\t\t\t);\n\t\t\tdefaultConfigurationIsVisible = 0;\n\t\t\tdefaultConfigurationName = Release;\n\t\t}};\n",
            id(&format!("config/{kind}/Debug")),
            id(&format!("config/{kind}/Release"))
        ));
    }
    out.push_str("/* End XCConfigurationList section */\n");
    out.push_str(&format!(
        "\t}};\n\trootObject = {project} /* Project object */;\n}}\n"
    ));
    out
}

/// The project's files, by their path under the output directory, without the icon images,
/// the game or the libraries.
pub fn files(app: &IosApp) -> Vec<(String, String)> {
    let name = &app.name;
    let mut files = vec![
        (format!("{name}.xcodeproj/project.pbxproj"), pbxproj(app)),
        (format!("{name}/main.m"), main_m(app.purchases)),
        (format!("{name}/Info.plist"), info_plist(app)),
        (
            format!("{name}/LaunchScreen.storyboard"),
            launch_screen().to_owned(),
        ),
        (
            format!("{name}/Assets.xcassets/Contents.json"),
            ASSETS_CONTENTS.to_owned(),
        ),
    ];
    if app.icloud {
        files.push((
            format!("{name}/{ENTITLEMENTS}"),
            ICLOUD_ENTITLEMENTS.to_owned(),
        ));
    }
    if app.purchases {
        files.push((format!("{name}/{STORE_SWIFT}"), STORE_SHIM.to_owned()));
        files.push((
            format!("{name}/{STORE_HEADER}"),
            STORE_SHIM_HEADER.to_owned(),
        ));
    }
    files
}

/// Writes the project's files into `out`, and the app icon set when `[package] app_icon`
/// names one.
pub fn write(project: &Project, app: &IosApp, out: &Path) -> Result<(), String> {
    for (path, text) in files(app) {
        let path = out.join(path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
        }
        // Unchanged files stay as they are, so Xcode does not reindex them.
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            continue;
        }
        std::fs::write(&path, text)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    if let Some(icon) = &project.manifest.package.app_icon {
        let source = crate::app_icons::load_source(&project.dir.join(icon))?;
        crate::app_icons::write_appiconset(
            &source,
            &out.join(&app.name)
                .join("Assets.xcassets/AppIcon.appiconset"),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> IosApp {
        IosApp {
            name: "blaster".into(),
            display_name: "Blaster & Co".into(),
            bundle_id: "com.studio.blaster".into(),
            version: "1.2.0".into(),
            build: "42".into(),
            minimum: IOS_MINIMUM.into(),
            orientation: IosOrientation::Landscape,
            team: Some("ABCDE12345".into()),
            permissions: vec![(
                "NSMicrophoneUsageDescription",
                "Voice chat with your team".into(),
            )],
            purchases: false,
            icloud: false,
            icon: true,
            device_link: Vec::new(),
            simulator_link: ["-framework", "Metal", "-lobjc"]
                .map(str::to_owned)
                .to_vec(),
        }
    }

    /// A game that sells (Phase 100A25) has the App Store's shim and starts it; one that does
    /// not has none of it.
    #[test]
    fn a_game_that_sells_has_the_store_shim() {
        let file = |app: &IosApp, name: &str| {
            let name = format!("blaster/{name}");
            files(app).into_iter().find(|(path, _)| *path == name)
        };
        let without = app();
        assert_eq!(file(&without, STORE_SWIFT), None);
        assert!(!pbxproj(&without).contains("swift"));
        assert!(!main_m(false).contains("ackee_store_start"));

        let with = IosApp {
            purchases: true,
            ..app()
        };
        let (_, shim) = file(&with, STORE_SWIFT).expect("the shim");
        assert!(shim.contains("@_cdecl(\"ackee_store_start\")"));
        assert!(file(&with, STORE_HEADER).is_some());
        let project = pbxproj(&with);
        let build = format!(
            "{} /* {STORE_SWIFT} */,",
            object_id("blaster/build/AckeeStore.swift")
        );
        assert!(project.contains(&build), "compiled with main.m");
        assert!(project.contains("SWIFT_OBJC_BRIDGING_HEADER = blaster/AckeeStore.h;"));
        let main = main_m(true);
        assert!(main.contains("    ackee_store_start();\n    return ackee_ios_main();"));
        assert!(main.contains("extern void ackee_store_start(void);"));
    }

    /// A game with `[platform.icloud]` is signed for iCloud; one without is not.
    #[test]
    fn a_game_in_icloud_is_signed_for_it() {
        assert!(!pbxproj(&app()).contains("ENTITLEMENTS"));
        let with = IosApp {
            icloud: true,
            ..app()
        };
        assert!(pbxproj(&with).contains("CODE_SIGN_ENTITLEMENTS = blaster/Game.entitlements;"));
        let files = files(&with);
        let (_, text) = files
            .iter()
            .find(|(path, _)| path == "blaster/Game.entitlements")
            .unwrap();
        assert!(text.contains("ubiquity-kvstore-identifier"));
    }

    /// The project's files against the recorded set in `tests/ios_project/`; run with
    /// `ACKEE_BLESS=1` to record them again after a deliberate change.
    #[test]
    fn the_project_matches_the_recorded_files() {
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ios_project");
        let bless = std::env::var_os("ACKEE_BLESS").is_some();
        for (path, text) in files(&app()) {
            let file = recorded.join(&path);
            if bless {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, &text).unwrap();
                continue;
            }
            let expected = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("{}: {e}; run with ACKEE_BLESS=1", file.display()))
                // A checkout on Windows may have given the recorded files its line endings.
                .replace('\r', "");
            assert!(
                expected == text,
                "{path} differs from the recorded file; run `ACKEE_BLESS=1 cargo test -p ackee_cli \
                 ios_project` if the change is meant"
            );
        }
    }

    /// UIKit ends an app built with the iOS 27 SDK that has no scene: the plist declares one
    /// and `main.m` writes the delegate it names, which puts winit's window on it.
    #[test]
    fn the_app_has_a_scene_for_its_window() {
        let plist = info_plist(&app());
        assert!(plist.contains("<key>UIApplicationSceneManifest</key>"));
        assert!(plist.contains("<string>AckeeSceneDelegate</string>"));
        let main = main_m(false);
        assert!(
            main.contains("@interface AckeeSceneDelegate : UIResponder <UIWindowSceneDelegate>")
        );
        assert!(main.contains("window.windowScene = AckeeScene;"));
        assert!(main.contains("return ackee_ios_main();"));
    }

    #[test]
    fn object_ids_are_stable_and_distinct() {
        assert_eq!(object_id("a"), object_id("a"));
        assert_ne!(object_id("blaster/target"), object_id("blaster/project"));
        assert_eq!(object_id("x").len(), 24);
        let project = pbxproj(&app());
        assert_eq!(project.matches("isa = PBXNativeTarget").count(), 1);
    }

    #[test]
    fn the_plist_carries_orientation_permissions_and_both_families() {
        let plist = info_plist(&app());
        assert!(plist.contains("<string>Blaster &amp; Co</string>"));
        assert!(plist.contains("NSMicrophoneUsageDescription"));
        assert!(!plist.contains("UIInterfaceOrientationPortrait<"));
        let project = pbxproj(&app());
        assert!(project.contains("TARGETED_DEVICE_FAMILY = \"1,2\";"));
        assert!(project.contains("DEVELOPMENT_TEAM = ABCDE12345;"));
        assert!(project.contains("IPHONEOS_DEPLOYMENT_TARGET = 16.0;"));
        assert!(project.contains("\"$(PROJECT_DIR)/lib/iphonesimulator/libblaster_player.a\""));
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(version_below("15.4", "16.0"));
        assert!(!version_below("16", "16.0"));
        assert!(!version_below("17.0", "16.0"));
        assert!(version_below("9.9", "16.0"));
    }

    #[test]
    fn values_are_quoted_only_when_they_must_be() {
        assert_eq!(value("Metal"), "Metal");
        assert_eq!(value("-framework"), "\"-framework\"");
        assert_eq!(value("$(TARGET_NAME)"), "\"$(TARGET_NAME)\"");
        assert_eq!(value("1,2"), "\"1,2\"");
    }
}
