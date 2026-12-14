// macOS Vision text recognition. All arguments are temporary Host-owned crops.
import Foundation
import Vision

struct Reading: Encodable {
    var text: String
    var confidence: Float
}

let readings = CommandLine.arguments.dropFirst().map { argument -> Reading in
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    do {
        try VNImageRequestHandler(url: URL(fileURLWithPath: argument)).perform([request])
    } catch {
        return Reading(text: "", confidence: 0)
    }
    let candidates = (request.results ?? []).compactMap { $0.topCandidates(1).first }
    return Reading(
        text: String(candidates.map(\.string).joined(separator: " ").prefix(2048)),
        confidence: candidates.map(\.confidence).min() ?? 0
    )
}
FileHandle.standardOutput.write(try JSONEncoder().encode(readings))
