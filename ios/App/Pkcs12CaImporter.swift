import Darwin
import Foundation
import Security

enum Pkcs12ImportError: LocalizedError {
    case invalidBase64
    case emptyPayload
    case invalidPassphraseOrArchive(OSStatus)
    case missingIdentity
    case certificateNotCA
    case keyExtractionFailed(String)
    case unsupportedKeyFormat(String)
    case persistenceFailed(String)

    var errorDescription: String? {
        switch self {
        case .invalidBase64:
            return "Invalid base64 PKCS#12 payload"
        case .emptyPayload:
            return "PKCS#12 payload is empty"
        case .invalidPassphraseOrArchive(let status):
            return "Unable to unlock PKCS#12 bundle (OSStatus \(status))"
        case .missingIdentity:
            return "PKCS#12 bundle does not contain a certificate + private key identity"
        case .certificateNotCA:
            return "PKCS#12 certificate is not a CA root certificate (BasicConstraints cA != true)"
        case .keyExtractionFailed(let detail):
            return "Unable to extract CA private key from PKCS#12: \(detail)"
        case .unsupportedKeyFormat(let detail):
            return "Unsupported CA private key format: \(detail)"
        case .persistenceFailed(let detail):
            return "Failed to save CA files into App Group container: \(detail)"
        }
    }
}

struct ImportedCAIdentity {
    let certDER: Data
    let certPEM: String
    let keyPEM: String
    let trustedByOS: Bool
}

/// Imports a password-protected `.p12` bundle, validates BasicConstraints `cA == true`,
/// converts the private key to PEM accepted by `zniff-core`, and atomically writes `ca.crt`/`ca.key` (`0600`).
enum Pkcs12CaImporter {
    static func importBundle(
        _ data: Data,
        password: String,
        into caDir: URL
    ) throws -> ImportedCAIdentity {
        guard !data.isEmpty else {
            throw Pkcs12ImportError.emptyPayload
        }

        var rawItems: CFArray?
        let options = [kSecImportExportPassphrase as String: password] as CFDictionary
        let status = SecPKCS12Import(data as CFData, options, &rawItems)
        guard status == errSecSuccess else {
            throw Pkcs12ImportError.invalidPassphraseOrArchive(status)
        }
        guard let items = rawItems as? [[String: Any]] else {
            throw Pkcs12ImportError.missingIdentity
        }

        var matchedIdentity: SecIdentity?
        for item in items {
            guard let rawObj = item[kSecImportItemIdentity as String] else { continue }
            let cfObj = rawObj as CFTypeRef
            if CFGetTypeID(cfObj) == SecIdentityGetTypeID() {
                matchedIdentity = unsafeDowncast(cfObj, to: SecIdentity.self)
                break
            }
        }
        guard let identity = matchedIdentity else {
            throw Pkcs12ImportError.missingIdentity
        }

        var certRef: SecCertificate?
        let certStatus = SecIdentityCopyCertificate(identity, &certRef)
        guard certStatus == errSecSuccess, let certRef else {
            throw Pkcs12ImportError.missingIdentity
        }
        let certDER = SecCertificateCopyData(certRef) as Data
        guard isCertificateAuthority(der: certDER) else {
            throw Pkcs12ImportError.certificateNotCA
        }

        var keyRef: SecKey?
        let keyStatus = SecIdentityCopyPrivateKey(identity, &keyRef)
        guard keyStatus == errSecSuccess, let keyRef else {
            throw Pkcs12ImportError.keyExtractionFailed("SecIdentityCopyPrivateKey status \(keyStatus)")
        }
        let keyPEM = try exportPrivateKeyPEM(keyRef)
        let certPEM = wrapPEM(label: "CERTIFICATE", der: certDER)

        try atomicWriteCAPair(certPEM: certPEM, keyPEM: keyPEM, into: caDir)
        let trusted = evaluateSystemTrust(for: certRef)
        return ImportedCAIdentity(
            certDER: certDER,
            certPEM: certPEM,
            keyPEM: keyPEM,
            trustedByOS: trusted
        )
    }

    static func evaluateSystemTrust(for cert: SecCertificate) -> Bool {
        var trust: SecTrust?
        let policy = SecPolicyCreateBasicX509()
        guard SecTrustCreateWithCertificates(cert, policy, &trust) == errSecSuccess,
              let trust
        else {
            return false
        }
        var error: CFError?
        return SecTrustEvaluateWithError(trust, &error)
    }

    // MARK: - Private Key PEM Conversion

    private static func exportPrivateKeyPEM(_ key: SecKey) throws -> String {
        var exportErr: Unmanaged<CFError>?
        guard let rawKey = SecKeyCopyExternalRepresentation(key, &exportErr) as Data? else {
            let desc = (exportErr?.takeRetainedValue() as Error?)?.localizedDescription ?? "unexportable key"
            throw Pkcs12ImportError.keyExtractionFailed(desc)
        }

        let attrs = (SecKeyCopyAttributes(key) as? [String: Any]) ?? [:]
        let keyType = attrs[kSecAttrKeyType as String] as? String
        let keyBits = (attrs[kSecAttrKeySizeInBits as String] as? NSNumber)?.intValue ?? 0

        if keyType == (kSecAttrKeyTypeRSA as String) {
            return wrapPEM(label: "RSA PRIVATE KEY", der: rawKey)
        }
        if keyType == (kSecAttrKeyTypeECSECPrimeRandom as String) || keyType == (kSecAttrKeyTypeEC as String) {
            let pkcs8 = try wrapECX963AsPKCS8(rawKey, keySizeBits: keyBits)
            return wrapPEM(label: "PRIVATE KEY", der: pkcs8)
        }
        throw Pkcs12ImportError.unsupportedKeyFormat(keyType ?? "unknown")
    }

    /// Converts Apple ANSI X9.63 EC private key (`0x04 || X || Y || K`) into PKCS#8 `PrivateKeyInfo` DER.
    private static func wrapECX963AsPKCS8(_ x963: Data, keySizeBits: Int) throws -> Data {
        let bytes = [UInt8](x963)
        guard bytes.first == 0x04 else {
            throw Pkcs12ImportError.unsupportedKeyFormat("EC key missing 0x04 uncompressed prefix")
        }

        let coordLen: Int
        let curveOID: [UInt8]
        if bytes.count == 1 + 3 * 32 && (keySizeBits == 0 || keySizeBits == 256) {
            coordLen = 32
            curveOID = [0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07] // prime256v1
        } else if bytes.count == 1 + 3 * 48 && (keySizeBits == 0 || keySizeBits == 384) {
            coordLen = 48
            curveOID = [0x06, 0x05, 0x2B, 0x81, 0x04, 0x00, 0x22] // secp384r1
        } else {
            throw Pkcs12ImportError.unsupportedKeyFormat(
                "unsupported EC X9.63 byte length \(bytes.count) (bits=\(keySizeBits))"
            )
        }

        let pubEnd = 1 + 2 * coordLen
        let pubPoint = Array(bytes[0..<pubEnd])
        let privScalar = Array(bytes[pubEnd..<(pubEnd + coordLen)])

        let ecPubKeyOID: [UInt8] = [0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]
        let bitStringPayload = [UInt8(0x00)] + pubPoint
        let pubExplicit = derTLV(tag: 0xA1, content: derTLV(tag: 0x03, content: bitStringPayload))
        let sec1Body = derTLV(tag: 0x02, content: [0x01])
            + derTLV(tag: 0x04, content: privScalar)
            + pubExplicit
        let sec1 = derTLV(tag: 0x30, content: sec1Body)

        let algId = derTLV(tag: 0x30, content: ecPubKeyOID + curveOID)
        let pkcs8Body = derTLV(tag: 0x02, content: [0x00])
            + algId
            + derTLV(tag: 0x04, content: sec1)
        return Data(derTLV(tag: 0x30, content: pkcs8Body))
    }

    private static func derTLV(tag: UInt8, content: [UInt8]) -> [UInt8] {
        var out = [tag]
        let len = content.count
        if len < 0x80 {
            out.append(UInt8(len))
        } else if len <= 0xFF {
            out.append(0x81)
            out.append(UInt8(len))
        } else {
            out.append(0x82)
            out.append(UInt8((len >> 8) & 0xFF))
            out.append(UInt8(len & 0xFF))
        }
        out.append(contentsOf: content)
        return out
    }

    private static func wrapPEM(label: String, der: Data) -> String {
        let b64 = der.base64EncodedString()
        var lines: [String] = ["-----BEGIN \(label)-----"]
        var idx = b64.startIndex
        while idx < b64.endIndex {
            let next = b64.index(idx, offsetBy: 64, limitedBy: b64.endIndex) ?? b64.endIndex
            lines.append(String(b64[idx..<next]))
            idx = next
        }
        lines.append("-----END \(label)-----")
        return lines.joined(separator: "\n") + "\n"
    }

    // MARK: - X.509 BasicConstraints Verification

    private static func isCertificateAuthority(der: Data) -> Bool {
        let bytes = [UInt8](der)
        guard let certBody = readTLV(bytes[...], expectedTag: 0x30)?.value,
              let tbsBody = readTLV(certBody, expectedTag: 0x30)?.value
        else {
            return false
        }

        var cursor = tbsBody
        while !cursor.isEmpty {
            guard let tlv = readTLV(cursor) else { return false }
            cursor = tlv.rest
            if tlv.tag == 0xA3 {
                return checkExtensionsForCA(tlv.value)
            }
        }
        return false
    }

    private static func checkExtensionsForCA(_ explicitExtSlice: ArraySlice<UInt8>) -> Bool {
        guard let seqBody = readTLV(explicitExtSlice, expectedTag: 0x30)?.value else {
            return false
        }
        let basicConstraintsOID: [UInt8] = [0x55, 0x1D, 0x13]
        var cursor = seqBody
        while !cursor.isEmpty {
            guard let ext = readTLV(cursor, expectedTag: 0x30) else { return false }
            cursor = ext.rest
            guard let oid = readTLV(ext.value, expectedTag: 0x06),
                  Array(oid.value) == basicConstraintsOID
            else {
                continue
            }
            var extRest = oid.rest
            if let maybeBool = readTLV(extRest), maybeBool.tag == 0x01 {
                extRest = maybeBool.rest
            }
            guard let octets = readTLV(extRest, expectedTag: 0x04)?.value,
                  let bcSeq = readTLV(octets, expectedTag: 0x30)?.value,
                  let caFlag = readTLV(bcSeq, expectedTag: 0x01)?.value
            else {
                return false
            }
            return caFlag.first.map { $0 != 0 } ?? false
        }
        return false
    }

    private static func readTLV(
        _ slice: ArraySlice<UInt8>,
        expectedTag: UInt8? = nil
    ) -> (tag: UInt8, value: ArraySlice<UInt8>, rest: ArraySlice<UInt8>)? {
        guard let firstIndex = slice.indices.first else { return nil }
        let tag = slice[firstIndex]
        if let expectedTag, tag != expectedTag {
            return nil
        }
        let lenIdx = slice.index(after: firstIndex)
        guard lenIdx < slice.endIndex else { return nil }
        let lenByte = slice[lenIdx]
        var cursor = slice.index(after: lenIdx)
        let length: Int
        if (lenByte & 0x80) == 0 {
            length = Int(lenByte)
        } else {
            let count = Int(lenByte & 0x7F)
            guard count > 0, count <= 4,
                  let endLen = slice.index(cursor, offsetBy: count, limitedBy: slice.endIndex)
            else {
                return nil
            }
            var acc = 0
            for b in slice[cursor..<endLen] {
                acc = (acc << 8) | Int(b)
            }
            length = acc
            cursor = endLen
        }
        guard let valueEnd = slice.index(cursor, offsetBy: length, limitedBy: slice.endIndex) else {
            return nil
        }
        return (tag, slice[cursor..<valueEnd], slice[valueEnd..<slice.endIndex])
    }

    // MARK: - Atomic POSIX Persistence

    private static func atomicWriteCAPair(certPEM: String, keyPEM: String, into dir: URL) throws {
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        } catch {
            throw Pkcs12ImportError.persistenceFailed(error.localizedDescription)
        }

        let suffix = UUID().uuidString
        let tmpKey = dir.appendingPathComponent("ca.key.tmp.\(suffix)")
        let tmpCrt = dir.appendingPathComponent("ca.crt.tmp.\(suffix)")
        let finalKey = dir.appendingPathComponent("ca.key")
        let finalCrt = dir.appendingPathComponent("ca.crt")

        do {
            try writeFileAtomically(Data(keyPEM.utf8), toTemp: tmpKey, mode: 0o600)
            try writeFileAtomically(Data(certPEM.utf8), toTemp: tmpCrt, mode: 0o644)
            try replaceFile(at: finalKey, with: tmpKey)
            try replaceFile(at: finalCrt, with: tmpCrt)
        } catch {
            try? FileManager.default.removeItem(at: tmpKey)
            try? FileManager.default.removeItem(at: tmpCrt)
            throw Pkcs12ImportError.persistenceFailed(error.localizedDescription)
        }
    }

    private static func writeFileAtomically(_ data: Data, toTemp url: URL, mode: mode_t) throws {
        let fd = open(url.path, O_WRONLY | O_CREAT | O_EXCL, mode)
        guard fd >= 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
        defer { close(fd) }

        try data.withUnsafeBytes { rawBuffer in
            var remaining = rawBuffer.count
            var offset = 0
            guard let base = rawBuffer.baseAddress else { return }
            while remaining > 0 {
                let written = Darwin.write(fd, base.advanced(by: offset), remaining)
                if written < 0 {
                    if errno == EINTR { continue }
                    throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                }
                offset += written
                remaining -= written
            }
        }
        _ = fsync(fd)
    }

    private static func replaceFile(at destination: URL, with source: URL) throws {
        if Darwin.rename(source.path, destination.path) != 0 {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
        }
    }
}
