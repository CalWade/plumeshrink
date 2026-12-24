import AVFoundation
import CoreGraphics
import Foundation
import VideoToolbox

struct Mismatch: Error, CustomStringConvertible {
    let description: String
    init(_ message: String) { description = message }
}

// Sample offscreen. This command-line test creates no player window, audio
// output, or application activation, even when run against a real recording.
func pixels(_ frame: CGImage) throws -> [UInt8] {
    let n = 32
    var bytes = [UInt8](repeating: 0, count: n * n * 4)
    try bytes.withUnsafeMutableBytes { raw in
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let ctx = CGContext(data: raw.baseAddress, width: n, height: n, bitsPerComponent: 8,
                                  bytesPerRow: n * 4, space: space,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw Mismatch("Cannot create offscreen RGB context") }
        ctx.interpolationQuality = .high
        ctx.draw(frame, in: CGRect(x: 0, y: 0, width: n, height: n))
    }
    return bytes
}

struct DecoderUnavailable: Error {}

struct PresentedFrame {
    let time: Double
    let width, height: Int
    let rgb: [UInt8]
}

// The native video composition applies the track's preferred transform. Read
// in playback order so an exact thumbnail seek is never needed on a long GOP.
func renderedFrames(_ asset: AVURLAsset, at times: [Double]) async throws -> [PresentedFrame] {
    guard let track = try await asset.loadTracks(withMediaType: .video).first
    else { throw Mismatch("No native video track") }
    guard try await track.load(.isDecodable) else { throw DecoderUnavailable() }
    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderVideoCompositionOutput(
        videoTracks: [track], videoSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA])
    output.videoComposition = try await AVVideoComposition.videoComposition(withPropertiesOf: asset)
    output.alwaysCopiesSampleData = false
    guard reader.canAdd(output) else { throw Mismatch("Native video composition unavailable") }
    reader.add(output)
    guard reader.startReading() else { throw reader.error ?? Mismatch("Cannot start native decoder") }
    var frames: [PresentedFrame] = []
    var previous: CMSampleBuffer?
    while try autoreleasepool(invoking: { () throws -> Bool in
        guard let current = output.copyNextSampleBuffer() else { return false }
        let pts = current.presentationTimeStamp.seconds
        while frames.count < times.count && pts >= times[frames.count] {
            let target = times[frames.count]
            let sample = previous.flatMap {
                abs($0.presentationTimeStamp.seconds - target) < abs(pts - target) ? $0 : nil
            } ?? current
            guard let buffer = sample.imageBuffer else { throw Mismatch("Missing decoded image") }
            var image: CGImage?
            guard VTCreateCGImageFromCVPixelBuffer(buffer, options: nil, imageOut: &image) == noErr,
                  let image else { throw Mismatch("Cannot read the presented frame") }
            frames.append(PresentedFrame(time: sample.presentationTimeStamp.seconds,
                                         width: image.width, height: image.height, rgb: try pixels(image)))
        }
        previous = current
        return true
    }) {}
    guard reader.status == .completed, frames.count == times.count
    else { throw reader.error ?? Mismatch("Native playback did not reach all sample times") }
    return frames
}

func compare(_ source: String, _ output: String) async throws {
    let original = AVURLAsset(url: URL(fileURLWithPath: source))
    let encoded = AVURLAsset(url: URL(fileURLWithPath: output))
    func corners(_ asset: AVURLAsset) async throws -> [CGPoint] {
        guard let track = try await asset.loadTracks(withMediaType: .video).first
        else { throw Mismatch("No native video track") }
        let (size, transform) = try await track.load(.naturalSize, .preferredTransform)
        return [CGPoint.zero, CGPoint(x: size.width, y: 0),
                CGPoint(x: 0, y: size.height), CGPoint(x: size.width, y: size.height)]
            .map { $0.applying(transform) }
    }
    let a = try await corners(original), b = try await corners(encoded)
    guard a == b else { throw Mismatch("Transformed corners differ: \(a) → \(b)") }
    let duration = try await original.load(.duration).seconds
    guard duration.isFinite && duration > 0 else { throw Mismatch("Invalid source duration") }
    let before, after: [PresentedFrame]
    do {
        before = try await renderedFrames(original, at: [0.2, 0.5, 0.8].map { duration * $0 })
        after = try await renderedFrames(encoded, at: before.map { $0.time })
    } catch let error as AVError where error.code == .decoderNotFound {
        // Some macOS VMs report isDecodable but fail when the reader starts.
        // Both real tracks must have passed the geometry check above.
        throw DecoderUnavailable()
    }
    var errors: [Double] = []
    for (ref, out) in zip(before, after) {
        guard ref.width == out.width, ref.height == out.height else {
            throw Mismatch("Presented frame dimensions differ at \(ref.time)")
        }
        guard abs(ref.time - out.time) <= 0.005 else {
            throw Mismatch("Native reader returned different frame times at \(ref.time)")
        }
        let p = ref.rgb, q = out.rgb
        var sum = 0
        for i in p.indices where i % 4 != 3 { sum += abs(Int(p[i]) - Int(q[i])) }
        let meanError = Double(sum) / Double(p.count / 4 * 3)
        guard meanError < 12 else { throw Mismatch("Oriented frame differs at \(ref.time): \(meanError)/255") }
        errors.append(meanError)
    }
    print("AVFoundation corners \(a); three oriented frames, mean RGB differences \(errors)")
}

do {
    guard CommandLine.arguments.count == 3 else { throw Mismatch("Expected source and output paths") }
    try await compare(CommandLine.arguments[1], CommandLine.arguments[2])
} catch is DecoderUnavailable {
    FileHandle.standardError.write(Data("Native decoder unavailable\n".utf8))
    exit(77)
} catch {
    FileHandle.standardError.write(Data("AVFoundation: \(error)\n".utf8))
    exit(1)
}
