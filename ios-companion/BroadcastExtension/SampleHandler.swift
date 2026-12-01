import Foundation
import ReplayKit
import VideoToolbox
import Network

/// ReplayKit Broadcast Upload Extension that captures the full iOS screen at native
/// resolution (up to 60 FPS), hardware-encodes H.264 with zero B-frames via VideoToolbox,
/// and streams MRV2 packets over USB (`usbmuxd` port 27184) or Wi-Fi LAN to the Desktop app.
final class SampleHandler: RPBroadcastSampleHandler {
    private let appGroupId = "group.com.mirroring.companion"
    private let defaultHost = "127.0.0.1"
    private let defaultPort: UInt16 = 27184

    private var connection: NWConnection?
    private var compressionSession: VTCompressionSession?
    private var encodedWidth: Int32 = 0
    private var encodedHeight: Int32 = 0
    private var sentHandshake = false
    private let sendQueue = DispatchQueue(label: "com.mirroring.companion.send", qos: .userInteractive)

    override func broadcastStarted(withSetupInfo setupInfo: [String: NSObject]?) {
        let defaults = UserDefaults(suiteName: appGroupId)
        let host = defaults?.string(forKey: "desktop_host") ?? defaultHost
        let portVal = defaults?.integer(forKey: "desktop_port") ?? Int(defaultPort)
        let port = NWEndpoint.Port(rawValue: UInt16(clamping: portVal > 0 ? portVal : Int(defaultPort))) ?? .init(integerLiteral: defaultPort)

        let tcpOptions = NWProtocolTCP.Options()
        tcpOptions.noDelay = true
        let params = NWParameters(tls: nil, tcp: tcpOptions)

        let conn = NWConnection(host: NWEndpoint.Host(host), port: port, using: params)
        self.connection = conn
        conn.start(queue: sendQueue)
    }

    override func broadcastFinished() {
        teardownEncoder()
        connection?.cancel()
        connection = nil
    }

    override func processSampleBuffer(_ sampleBuffer: CMSampleBuffer, with sampleBufferType: RPSampleBufferType) {
        guard sampleBufferType == .video,
              let imageBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
            return
        }

        let width = Int32(CVPixelBufferGetWidth(imageBuffer)) & ~1
        let height = Int32(CVPixelBufferGetHeight(imageBuffer)) & ~1
        if width <= 0 || height <= 0 { return }

        if compressionSession == nil || width != encodedWidth || height != encodedHeight {
            let isResize = encodedWidth != 0
            setupEncoder(width: width, height: height)
            if !sentHandshake {
                sendHandshake(width: UInt16(width), height: UInt16(height), fps: 60)
                sentHandshake = true
            } else if isResize {
                sendDisplayConfig(width: UInt16(width), height: UInt16(height), fps: 60, rotation: width > height ? 1 : 0)
            }
        }

        guard let session = compressionSession else { return }
        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let duration = CMSampleBufferGetDuration(sampleBuffer)
        var infoFlags = VTEncodeInfoFlags()

        VTCompressionSessionEncodeFrame(
            session,
            imageBuffer: imageBuffer,
            presentationTimeStamp: pts,
            duration: duration,
            frameProperties: nil,
            sourceFrameRefcon: nil,
            infoFlagsOut: &infoFlags
        )
    }

    private func setupEncoder(width: Int32, height: Int32) {
        teardownEncoder()
        encodedWidth = width
        encodedHeight = height

        var session: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            width: width,
            height: height,
            codecType: kCMVideoCodecType_H264,
            encoderSpecification: nil,
            imageBufferAttributes: nil,
            compressedDataAllocator: nil,
            outputCallback: compressionCallback,
            refcon: Unmanaged.passUnretained(self).toOpaque(),
            compressionSessionOut: &session
        )

        guard status == noErr, let vt = session else { return }

        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_H264_High_AutoLevel)
        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_AverageBitRate, value: 16_000_000 as CFNumber)
        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: 60 as CFNumber)
        VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: 60 as CFNumber)
        VTCompressionSessionPrepareToEncodeFrames(vt)

        self.compressionSession = vt
    }

    private func teardownEncoder() {
        if let vt = compressionSession {
            VTCompressionSessionInvalidate(vt)
            compressionSession = nil
        }
    }

    fileprivate func handleEncodedSample(_ sampleBuffer: CMSampleBuffer) {
        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[CFString: Any]] else {
            return
        }
        let notSync = (attachments.first?[kCMSampleAttachmentKey_NotSync] as? Bool) ?? false
        let isKeyframe = !notSync

        let ptsSeconds = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sampleBuffer))
        let ptsUs = Int64(ptsSeconds * 1_000_000.0)

        // Emit SPS + PPS config packet before keyframes
        if isKeyframe, let formatDesc = CMSampleBufferGetFormatDescription(sampleBuffer) {
            if let configAnnexB = extractSpsPpsAnnexB(formatDesc) {
                sendPacket(kind: 1, ptsUs: ptsUs, flags: 0x02, payload: configAnnexB)
            }
        }

        guard let dataBuffer = CMSampleBufferGetDataBuffer(sampleBuffer) else { return }
        var totalLength = 0
        var dataPointer: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(
            dataBuffer,
            atOffset: 0,
            lengthAtOffsetOut: nil,
            totalLengthOut: &totalLength,
            dataPointerOut: &dataPointer
        ) == kCMBlockBufferNoErr, let basePtr = dataPointer else {
            return
        }

        // Convert 4-byte AVCC length-prefixed NALs to Annex-B (00 00 00 01)
        var annexB = Data(capacity: totalLength + 16)
        let startCode: [UInt8] = [0x00, 0x00, 0x00, 0x01]
        var offset = 0
        while offset + 4 <= totalLength {
            var nalLenBE: UInt32 = 0
            memcpy(&nalLenBE, basePtr.advanced(by: offset), 4)
            let nalLen = Int(UInt32(bigEndian: nalLenBE))
            offset += 4
            guard nalLen > 0, offset + nalLen <= totalLength else { break }
            annexB.append(contentsOf: startCode)
            annexB.append(UnsafeBufferPointer(
                start: UnsafeRawPointer(basePtr.advanced(by: offset)).assumingMemoryBound(to: UInt8.self),
                count: nalLen
            ))
            offset += nalLen
        }

        if !annexB.isEmpty {
            sendPacket(kind: 1, ptsUs: ptsUs, flags: isKeyframe ? 0x01 : 0x00, payload: annexB)
        }
    }

    private func extractSpsPpsAnnexB(_ formatDesc: CMFormatDescription) -> Data? {
        var spsPtr: UnsafePointer<UInt8>?
        var spsSize = 0
        var ppsPtr: UnsafePointer<UInt8>?
        var ppsSize = 0

        guard CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            formatDesc, parameterSetIndex: 0,
            parameterSetPointerOut: &spsPtr, parameterSetSizeOut: &spsSize,
            parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil
        ) == noErr,
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            formatDesc, parameterSetIndex: 1,
            parameterSetPointerOut: &ppsPtr, parameterSetSizeOut: &ppsSize,
            parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil
        ) == noErr,
        let sps = spsPtr, let pps = ppsPtr else {
            return nil
        }

        let startCode: [UInt8] = [0x00, 0x00, 0x00, 0x01]
        var out = Data(capacity: 8 + spsSize + ppsSize)
        out.append(contentsOf: startCode)
        out.append(sps, count: spsSize)
        out.append(contentsOf: startCode)
        out.append(pps, count: ppsSize)
        return out
    }

    private func sendHandshake(width: UInt16, height: UInt16, fps: UInt16) {
        var buf = Data(capacity: 16)
        var magic = UInt32(0x4D52_5632).bigEndian // "MRV2"
        var w = width.bigEndian
        var h = height.bigEndian
        var f = fps.bigEndian
        withUnsafeBytes(of: &magic) { buf.append(contentsOf: $0) }
        withUnsafeBytes(of: &w) { buf.append(contentsOf: $0) }
        withUnsafeBytes(of: &h) { buf.append(contentsOf: $0) }
        withUnsafeBytes(of: &f) { buf.append(contentsOf: $0) }
        buf.append(1) // CODEC_H264
        buf.append(0) // rotation 0
        buf.append(0) // AUDIO_NONE
        buf.append(0)
        buf.append(contentsOf: [0, 0])
        connection?.send(content: buf, completion: .contentProcessed { _ in })
    }

    private func sendDisplayConfig(width: UInt16, height: UInt16, fps: UInt16, rotation: UInt8) {
        var payload = Data(capacity: 6)
        var w = width.bigEndian
        var h = height.bigEndian
        var f = fps.bigEndian
        withUnsafeBytes(of: &w) { payload.append(contentsOf: $0) }
        withUnsafeBytes(of: &h) { payload.append(contentsOf: $0) }
        withUnsafeBytes(of: &f) { payload.append(contentsOf: $0) }
        sendPacket(kind: 3, ptsUs: 0, flags: rotation, payload: payload)
    }

    private func sendPacket(kind: UInt8, ptsUs: Int64, flags: UInt8, payload: Data) {
        var packet = Data(capacity: 14 + payload.count)
        packet.append(kind)
        var ptsBE = ptsUs.bigEndian
        var lenBE = UInt32(payload.count).bigEndian
        withUnsafeBytes(of: &ptsBE) { packet.append(contentsOf: $0) }
        packet.append(flags)
        withUnsafeBytes(of: &lenBE) { packet.append(contentsOf: $0) }
        packet.append(payload)
        connection?.send(content: packet, completion: .contentProcessed { _ in })
    }
}

private func compressionCallback(
    outputCallbackRefCon: UnsafeMutableRawPointer?,
    sourceFrameRefCon: UnsafeMutableRawPointer?,
    status: OSStatus,
    infoFlags: VTEncodeInfoFlags,
    sampleBuffer: CMSampleBuffer?
) {
    guard status == noErr,
          let refCon = outputCallbackRefCon,
          let sb = sampleBuffer else {
        return
    }
    let handler = Unmanaged<SampleHandler>.fromOpaque(refCon).takeUnretainedValue()
    handler.handleEncodedSample(sb)
}
