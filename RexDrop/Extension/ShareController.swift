import SwiftUI
import UniformTypeIdentifiers

final class ShareController: UIViewController {
    private let transfer = UUID()

    override func viewDidLoad() {
        super.viewDidLoad()
        let items = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        let picker = PickerView(count: items.count, send: { [weak self] pane in
            guard let self else { throw CancellationError() }
            let url = FileManager.default.temporaryDirectory.appendingPathComponent(self.transfer.uuidString)
            defer { try? FileManager.default.removeItem(at: url) }
            try await Self.pack(items, into: url)
            return try await Bridge.shared.send(url, to: pane, transfer: self.transfer)
        }, close: { [weak self] in
            self?.extensionContext?.completeRequest(returningItems: nil)
        })
        let child = UIHostingController(rootView: picker)
        addChild(child)
        child.view.frame = view.bounds
        child.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(child.view)
        child.didMove(toParent: self)
        isModalInPresentation = true
    }

    // Frame each file as one JSON line [byte count, extension] followed by raw bytes.
    // Item provider URLs are only valid for the duration of their callbacks.
    nonisolated static func pack(_ items: [NSItemProvider], into url: URL) async throws {
        guard (1...20).contains(items.count) else { throw DropError("Choose 1–20 files.") }
        try Data().write(to: url)
        let out = try FileHandle(forWritingTo: url)
        defer { try? out.close() }
        for item in items {
            let types = item.registeredContentTypes
            if let type = types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                    item.loadFileRepresentation(forTypeIdentifier: type.identifier) { file, error in
                        continuation.resume(with: Result {
                            guard let file else { throw error ?? DropError("Couldn’t read the shared file.") }
                            try append(file, type: type, to: out)
                        })
                    }
                }
            } else if item.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                    item.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { value, error in
                        continuation.resume(with: Result {
                            guard let file = value as? URL, file.isFileURL else {
                                throw error ?? DropError("Couldn’t open the shared file.")
                            }
                            let scoped = file.startAccessingSecurityScopedResource()
                            defer { if scoped { file.stopAccessingSecurityScopedResource() } }
                            try append(file, type: .data, to: out)
                        })
                    }
                }
            } else {
                throw DropError("This item can’t be shared as a file.")
            }
        }
    }

    nonisolated static func append(_ file: URL, type: UTType, to out: FileHandle) throws {
        guard try file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
            throw DropError("Select files instead of a folder.")
        }
        let input = try FileHandle(forReadingFrom: file)
        defer { try? input.close() }
        let size = try input.seekToEnd()
        try input.seek(toOffset: 0)
        guard try out.offset() + size + 128 <= 256 * 1024 * 1024 else {
            throw DropError("Choose less than 256 MB at a time.")
        }
        let suffix = file.pathExtension.isEmpty ? type.preferredFilenameExtension ?? "" : file.pathExtension
        try out.write(contentsOf: JSONSerialization.data(withJSONObject: [size, String(suffix.prefix(12))]))
        try out.write(contentsOf: Data([10]))
        while let bytes = try input.read(upToCount: 256 * 1024), !bytes.isEmpty {
            try out.write(contentsOf: bytes)
        }
    }
}
