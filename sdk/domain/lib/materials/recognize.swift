// macOS Vision text recognition. All arguments are temporary Host-owned crops.
import Foundation
import Vision

struct Reading: Encodable {
    var text: String
    var confidence: Float?
    var error: Bool
}

let arguments = Array(CommandLine.arguments.dropFirst())
if arguments == ["--probe"] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    let languages = try request.supportedRecognitionLanguages()
    let info: [String: Any] = ["languages": languages, "revision": String(request.revision)]
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: info))
} else {
    let readings = arguments.map { argument -> Reading in
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        do {
            try VNImageRequestHandler(url: URL(fileURLWithPath: argument)).perform([request])
        } catch {
            return Reading(text: "", confidence: nil, error: true)
        }
        let candidates = (request.results ?? []).compactMap { $0.topCandidates(1).first }
        return Reading(
            text: String(candidates.map(\.string).joined(separator: " ").prefix(2048)),
            confidence: candidates.map(\.confidence).min(), error: false
        )
    }
    FileHandle.standardOutput.write(try JSONEncoder().encode(readings))
}
