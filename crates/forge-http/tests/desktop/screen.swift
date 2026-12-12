import AppKit
import CoreVideo

@main struct ScreenTests {
    static func buffer(_ byte: UInt8, row: Int = 256) throws -> CVPixelBuffer {
        var pixel: CVPixelBuffer?
        let status = CVPixelBufferCreate(nil, 258, 257, kCVPixelFormatType_32BGRA, nil, &pixel)
        guard status == kCVReturnSuccess, let pixel else { throw CaptureError.bitmap }
        CVPixelBufferLockBaseAddress(pixel, [])
        defer { CVPixelBufferUnlockBaseAddress(pixel, []) }
        guard let bytes = CVPixelBufferGetBaseAddress(pixel) else { throw CaptureError.bitmap }
        memset(bytes, 0, CVPixelBufferGetBytesPerRow(pixel) * 257)
        bytes.storeBytes(of: byte, toByteOffset: row * CVPixelBufferGetBytesPerRow(pixel) + 257 * 4 + 2, as: UInt8.self)
        return pixel
    }

    static func main() throws {
        let limited = Capture()
        limited.payloadLimit = 1
        limited.latest = try buffer(255)
        var locations = Set<Int>()
        for _ in 0..<4 {
            guard let frame = try limited.frame(.Clarity), let tile = frame.tiles.first else { throw CaptureError.encode }
            precondition(frame.tiles.count == 1)
            locations.insert(tile.y * 258 + tile.x)
        }
        precondition(locations.count == 4)
        let quiet = try limited.frame(.Clarity)
        precondition(quiet?.tiles.isEmpty == true)
        let capture = Capture()
        capture.latest = try buffer(0)
        let initial = try capture.frame(.Clarity)
        precondition(initial?.tiles.count == 4)
        capture.latest = try buffer(0)
        let idle = try capture.frame(.Clarity)
        precondition(idle?.tiles.isEmpty == true)
        capture.latest = try buffer(255)
        guard let change = try capture.frame(.Balanced), let tile = change.tiles.first else { throw CaptureError.encode }
        precondition(change.tiles.count == 1 && tile.x == 256 && tile.y == 256)
        precondition(tile.pixels.starts(with: [255,216]))
        guard let restored = try capture.frame(.Balanced)?.tiles.first, let image = NSBitmapImageRep(data: restored.pixels) else { throw CaptureError.encode }
        precondition(image.pixelsWide == 2 && image.pixelsHigh == 1)
        precondition(image.colorAt(x: 1,y: 0)?.redComponent == 1)
        let settled = try capture.frame(.Balanced)
        precondition(settled?.tiles.isEmpty == true)
        capture.latest = try buffer(255,row:255)
        let displaced = try capture.frame(.Clarity)
        precondition(displaced?.copies.contains { $0.y == 0 && $0.source == 1 && $0.x == 256 } == true)
    }
}
