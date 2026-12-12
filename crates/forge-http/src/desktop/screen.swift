import AppKit
import ScreenCaptureKit
import UniformTypeIdentifiers

enum Quality: String, Decodable { case Clarity, Native, Balanced, Competitive }
enum Keyboard: String, Decodable { case Familiar, Native, Physical }
enum Button: String, Decodable { case Left, Right, Middle }
enum Action: Decodable {
    case readClipboard, writeClipboard(String)
    case text(String)
    case key(UInt16, UInt8, Bool)
    case move(UInt32, UInt32)
    case click(UInt32, UInt32, Button, Bool)
    case wheel(Int32, Int32)
    case reset

    enum Field: CodingKey { case kind, text, code, flags, down, x, y, button }
    enum Kind: String, Decodable { case ReadClipboard, WriteClipboard, Text, Key, Move, Click, Wheel, Reset }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Field.self)
        switch try c.decode(Kind.self, forKey: .kind) {
        case .ReadClipboard: self = .readClipboard
        case .WriteClipboard: self = .writeClipboard(try c.decode(String.self, forKey: .text))
        case .Text: self = .text(try c.decode(String.self, forKey: .text))
        case .Key: self = try .key(c.decode(UInt16.self, forKey: .code), c.decode(UInt8.self, forKey: .flags), c.decode(Bool.self, forKey: .down))
        case .Move: self = try .move(c.decode(UInt32.self, forKey: .x), c.decode(UInt32.self, forKey: .y))
        case .Click: self = try .click(c.decode(UInt32.self, forKey: .x), c.decode(UInt32.self, forKey: .y), c.decode(Button.self, forKey: .button), c.decode(Bool.self, forKey: .down))
        case .Wheel: self = try .wheel(c.decode(Int32.self, forKey: .x), c.decode(Int32.self, forKey: .y))
        case .Reset: self = .reset
        }
    }
}

struct Poll: Decodable {
    let capture: Bool
    let quality: Quality
    let keyboard: Keyboard
    let events: [Action]
}

final class Input {
    var held = Set<UInt16>()
    var buttons = Set<Button>()
    var position = CGPoint.zero
    let bounds: CGRect
    let width: Int
    let height: Int

    init(_ display: SCDisplay, _ width: Int, _ height: Int) {
        bounds = CGDisplayBounds(display.displayID)
        self.width = width
        self.height = height
    }

    func point(_ x: UInt32, _ y: UInt32) -> CGPoint {
        CGPoint(x: bounds.minX + CGFloat(min(Int(x),width-1)) * bounds.width / CGFloat(width),
                y: bounds.minY + CGFloat(min(Int(y),height-1)) * bounds.height / CGFloat(height))
    }

    func mouse(_ type: CGEventType, _ button: CGMouseButton) {
        CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: position, mouseButton: button)?.post(tap: .cghidEventTap)
    }

    func click(_ button: Button, _ down: Bool) {
        if down { buttons.insert(button) } else { buttons.remove(button) }
        switch button {
        case .Left: mouse(down ? .leftMouseDown : .leftMouseUp, .left)
        case .Right: mouse(down ? .rightMouseDown : .rightMouseUp, .right)
        case .Middle: mouse(down ? .otherMouseDown : .otherMouseUp, .center)
        }
    }

    func reset() {
        for code in held {
            CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false)?.post(tap: .cghidEventTap)
        }
        held.removeAll()
        for button in buttons { click(button, false) }
    }

    func apply(_ poll: Poll) throws -> String? {
        var clipboard: String?
        for action in poll.events {
            switch action {
            case .readClipboard:
                if let text = NSPasteboard.general.string(forType: .string), text.utf8.count <= 65536 { clipboard = text }
            case let .writeClipboard(text):
                NSPasteboard.general.clearContents()
                guard NSPasteboard.general.setString(text, forType:.string) else { throw CaptureError.clipboard }
            case .reset: reset()
            case let .move(x,y):
                position = point(x,y)
                if buttons.contains(.Left) { mouse(.leftMouseDragged, .left) }
                else if buttons.contains(.Right) { mouse(.rightMouseDragged, .right) }
                else if buttons.contains(.Middle) { mouse(.otherMouseDragged, .center) }
                else { mouse(.mouseMoved, .left) }
            case let .click(x,y,button,down):
                position = point(x,y)
                click(button, down)
            case let .wheel(x,y):
                CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: 0 &- y, wheel2: 0 &- x, wheel3: 0)?.post(tap: .cghidEventTap)
            case let .text(text):
                for scalar in text.unicodeScalars {
                    let units = Array(String(scalar).utf16)
                    for down in [true,false] {
                        let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
                        event?.flags = []
                        event?.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
                        event?.post(tap: .cghidEventTap)
                    }
                }
            case let .key(code,bits,down):
                if down { held.insert(code) } else { held.remove(code) }
                var flags: CGEventFlags = []
                let app = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
                let terminal = app == "com.apple.Terminal" || app == "com.googlecode.iterm2" || app == "com.mitchellh.ghostty"
                if bits & 1 != 0 { flags.insert(.maskShift) }
                if bits & 2 != 0 {
                    let familiar = poll.keyboard == .Familiar && !terminal
                    flags.insert(familiar ? ([123,124].contains(code) ? .maskAlternate : .maskCommand) : .maskControl)
                }
                if bits & 4 != 0 { flags.insert(poll.keyboard == .Familiar && code == 48 ? .maskCommand : .maskAlternate) }
                if bits & 8 != 0 { flags.insert(.maskCommand) }
                let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
                event?.flags = flags
                event?.post(tap: .cghidEventTap)
            }
        }
        return clipboard
    }
}

struct Tile: Encodable {
    let x: Int
    let y: Int
    let pixels: Data
}
struct CopyRows: Encodable {
    let x: Int
    let y: Int
    let source: Int
    let width: Int
    let height: Int
}
struct Frame: Encodable {
    var clipboard: String?
    var copies = [CopyRows]()
    let width: Int
    let height: Int
    let tiles: [Tile]
}
enum CaptureError: Error { case display, bitmap, encode, clipboard }

final class Capture: NSObject, SCStreamOutput {
    let lock = NSLock()
    var latest: CVPixelBuffer?
    var previous: CVPixelBuffer?
    var refine = Set<Int>()
    var deferred = Set<Int>()
    var nextTile = 0
    var payloadLimit = 8 * 1024 * 1024

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard let buffer = sample.imageBuffer else { return }
        lock.withLock { latest = buffer }
    }

    func frame(_ quality: Quality) throws -> Frame? {
        guard let buffer = lock.withLock({ latest }) else { return nil }
        let w = CVPixelBufferGetWidth(buffer), h = CVPixelBufferGetHeight(buffer)
        let stride = CVPixelBufferGetBytesPerRow(buffer)
        let old = previous
        if buffer === old && refine.isEmpty && deferred.isEmpty { return Frame(width: w, height: h, tiles: []) }
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        if let old { CVPixelBufferLockBaseAddress(old, .readOnly) }
        defer {
            CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
            if let old { CVPixelBufferUnlockBaseAddress(old, .readOnly) }
        }
        guard let data = CVPixelBufferGetBaseAddress(buffer), let color = CGColorSpace(name: CGColorSpace.sRGB) else { throw CaptureError.bitmap }
        let prior = old.flatMap { CVPixelBufferGetWidth($0) == w && CVPixelBufferGetBytesPerRow($0) == stride && CVPixelBufferGetHeight($0) == h ? CVPixelBufferGetBaseAddress($0) : nil }
        let edge = 256
        var tiles = [Tile]()
        var copies = [CopyRows]()
        if prior == nil {
            deferred.removeAll()
            refine.removeAll()
            nextTile = 0
        }
        let losslessBase = refine.isEmpty && deferred.isEmpty
        var total = 0
        let columns = (w + edge - 1) / edge
        let count = columns * ((h + edge - 1) / edge)
        let first = nextTile
        var saturated = false
        var shift = 0
        for index in 0..<count {
            let number = (first + index) % count
            let x = number % columns * edge, y = number / columns * edge
            let width = min(w-x,edge), height = min(h-y,edge)
            let start = y * stride + x * 4
            let dirty = prior.map { base in
                (0..<height).contains { row in
                    let offset = start + row * stride
                    return memcmp(data + offset, base + offset, width * 4) != 0
                }
            } ?? true
            if !dirty && !refine.contains(start) && !deferred.contains(start) { continue }
            if total >= payloadLimit {
                if !saturated { nextTile = number; saturated = true }
                deferred.insert(start)
                continue
            }
            deferred.remove(start)
            if dirty, losslessBase, let prior, quality == .Clarity || quality == .Native {
                func matches(_ offset: Int) -> Bool {
                    guard offset != 0, y + offset >= 0, y + offset + height <= h else { return false }
                    let check = start + height / 2 * stride
                    guard memcmp(data + check,prior + check + offset * stride,width * 4) == 0 else { return false }
                    for row in 0..<height {
                        let line = start + row * stride
                        if memcmp(data + line,prior + line + offset * stride,width * 4) != 0 { return false }
                    }
                    return true
                }
                if !matches(shift) {
                    shift = 0
                    for n in 1...128 {
                        if matches(n) { shift = n; break }
                        if matches(-n) { shift = -n; break }
                    }
                }
                if shift != 0 {
                    copies.append(CopyRows(x:x,y:y,source:y+shift,width:width,height:height))
                    continue
                }
            }
            let lossy = dirty && (quality == .Competitive || quality == .Balanced)
            if lossy { refine.insert(start) } else { refine.remove(start) }
            let info = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue
            guard let context = CGContext(data: data + start, width: width, height: height, bitsPerComponent: 8, bytesPerRow: stride, space: color, bitmapInfo: info),
                  let image = context.makeImage() else { throw CaptureError.bitmap }
            let encoded = NSMutableData()
            let type = lossy ? UTType.jpeg : UTType.png
            guard let destination = CGImageDestinationCreateWithData(encoded,type.identifier as CFString,1,nil) else { throw CaptureError.encode }
            CGImageDestinationAddImage(destination,image,[kCGImageDestinationLossyCompressionQuality: quality == .Competitive ? 0.62 : 0.87] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { throw CaptureError.encode }
            total += encoded.length
            tiles.append(Tile(x: x,y: y,pixels: encoded as Data))
        }
        previous = buffer
        return Frame(copies:copies,width: w,height: h,tiles: tiles)
    }
}

#if !SCREEN_TESTS
@main struct Screen {
    static func main() async throws {
        if CommandLine.arguments.contains("--permissions") {
            let alert = NSAlert()
            alert.messageText = "Allow remote desktop for paired Editors?"
            alert.informativeText = "Paired devices can see and control this Mac while Forge is running. Revoke Screen Recording or Accessibility in System Settings to stop sharing."
            alert.addButton(withTitle: "Continue")
            alert.addButton(withTitle: "Cancel")
            guard alert.runModal() == .alertFirstButtonReturn else { return }
            let recording = CGRequestScreenCaptureAccess()
            let trusted = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
            if !recording || !trusted {
                let settings = NSAlert()
                settings.messageText = "Finish setup in Privacy & Security"
                settings.informativeText = "Enable Artisan Screen under Screen Recording and Accessibility, then reconnect from Artisan Editor."
                settings.runModal()
            }
            return
        }
        guard let first = readLine() else { return }
        guard CGPreflightScreenCaptureAccess(), AXIsProcessTrusted() else {
            print(#"{"Failed":"Permissions"}"#)
            fflush(stdout)
            return
        }
        let content = try await SCShareableContent.excludingDesktopWindows(false,onScreenWindowsOnly: true)
        guard let display = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) else { throw CaptureError.display }
        let filter = SCContentFilter(display: display, excludingWindows: [])
        let config = SCStreamConfiguration()
        config.width = Int(filter.contentRect.width * CGFloat(filter.pointPixelScale))
        config.height = Int(filter.contentRect.height * CGFloat(filter.pointPixelScale))
        config.showsCursor = false
        config.colorSpaceName = CGColorSpace.sRGB
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.queueDepth = 5
        config.minimumFrameInterval = CMTime(value: 1,timescale: 240)
        let input = Input(display,config.width,config.height)
        defer { input.reset() }
        let stream = SCStream(filter: filter,configuration: config,delegate: nil)
        let capture = Capture()
        try stream.addStreamOutput(capture,type: .screen,sampleHandlerQueue: DispatchQueue(label: "screen"))
        try await stream.startCapture()
        var next: String? = first
        while let line = next {
            let poll = try JSONDecoder().decode(Poll.self,from: Data(line.utf8))
            let clipboard = try input.apply(poll)
            let frame = try autoreleasepool { poll.capture ? try capture.frame(poll.quality) : nil }
            var result = frame ?? Frame(width: config.width,height: config.height,tiles: [])
            result.clipboard = clipboard
            var bytes = try JSONEncoder().encode(["Frame":result])
            bytes.append(10)
            try FileHandle.standardOutput.write(contentsOf: bytes)
            next = readLine()
        }
        try await stream.stopCapture()
    }
}
#endif
