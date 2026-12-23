import AppKit
import Emu198xKit
import MetalKit
import SwiftUI

/// The machine's picture, drawn by ``SharpRenderer``, and the keyboard
/// focus for typing into the machine.
struct ScreenView: NSViewRepresentable {
    let loop: EmulatorLoop
    let pixelAspect: Float
    let integerScale: Bool
    let session: MachineSession
    let windowScale: WindowScale

    func makeNSView(context: Context) -> ScreenNSView {
        let view = ScreenNSView(
            loop: loop, pixelAspect: pixelAspect, integerScale: integerScale, session: session)
        view.windowScale = windowScale
        windowScale.view = view
        return view
    }

    func updateNSView(_ view: ScreenNSView, context: Context) {
        view.show(loop, pixelAspect: pixelAspect, integerScale: integerScale)
    }
}

/// View > Window Scale: sizes the window to show the picture at a
/// whole-number scale, in points, as the other hosts do.
@MainActor
@Observable
final class WindowScale {
    @ObservationIgnored fileprivate weak var view: ScreenNSView?
    /// The scale the picture area is sized for now, if it is one of them.
    private(set) var current: Int?
    /// The scales that fit on the window's screen.
    private(set) var available: Set<Int> = []

    func set(_ scale: Int) {
        guard let view, let window = view.window, let frame = frame(for: scale) else { return }
        window.setFrame(frame, display: true, animate: true)
        view.updateScale()
    }

    /// The window's frame with the picture area at `scale`: what surrounds
    /// the picture keeps its size, and the top left corner stays put unless
    /// that would push the window off its screen.
    private func frame(for scale: Int) -> CGRect? {
        guard let view, let window = view.window, let screen = window.screen?.visibleFrame,
              !window.styleMask.contains(.fullScreen), let picture = view.pictureSize(at: scale)
        else { return nil }
        let size = CGSize(width: window.frame.width + picture.width - view.bounds.width,
                          height: window.frame.height + picture.height - view.bounds.height)
        guard size.width <= screen.width, size.height <= screen.height else { return nil }
        return CGRect(
            x: min(max(window.frame.minX, screen.minX), screen.maxX - size.width),
            y: min(max(window.frame.maxY - size.height, screen.minY), screen.maxY - size.height),
            width: size.width, height: size.height)
    }

    fileprivate func update() {
        let current = PictureFit.windowScales.first { view?.pictureSize(at: $0) == view?.bounds.size }
        let available = Set(PictureFit.windowScales.filter { frame(for: $0) != nil })
        if current != self.current { self.current = current }
        if available != self.available { self.available = available }
    }
}

final class ScreenNSView: MTKView {
    fileprivate weak var windowScale: WindowScale?
    private var frames: FrameSlot
    private var pixelAspect: Float
    private weak var session: MachineSession?
    private var renderer: SharpRenderer?
    private var heldModifiers: Set<String> = []

    init(loop: EmulatorLoop, pixelAspect: Float, integerScale: Bool, session: MachineSession) {
        self.session = session
        frames = loop.frames
        self.pixelAspect = pixelAspect
        super.init(frame: .zero, device: MTLCreateSystemDefaultDevice())
        (layer as? CAMetalLayer)?.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        renderer = SharpRenderer(
            view: self, frames: loop.frames, pixelAspect: pixelAspect, integerScale: integerScale)
        delegate = renderer
        renderer?.frameSizeChanged = { [weak self] in self?.updateScale() }
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not used from a nib") }

    func show(_ loop: EmulatorLoop, pixelAspect: Float, integerScale: Bool) {
        frames = loop.frames
        self.pixelAspect = pixelAspect
        renderer?.show(loop.frames, pixelAspect: pixelAspect, integerScale: integerScale)
        updateScale()
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        updateScale()
    }

    /// The picture's size at `scale`, in points, once there is a frame.
    fileprivate func pictureSize(at scale: Int) -> CGSize? {
        guard let frame = frames.frame(after: 0)?.frame else { return nil }
        return PictureFit.windowSize(
            source: CGSize(width: frame.width, height: frame.height),
            pixelAspect: Double(pixelAspect), scale: scale)
    }

    /// Brings the menu up to date, after the layout pass that called this.
    fileprivate func updateScale() {
        Task { [weak self] in self?.windowScale?.update() }
    }

    override var acceptsFirstResponder: Bool { true }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        NotificationCenter.default.removeObserver(self)
        guard let window else { return }
        updateScale()
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowChangedScreen),
            name: NSWindow.didChangeScreenNotification, object: window)
        window.makeFirstResponder(self)
        NotificationCenter.default.addObserver(
            self, selector: #selector(windowLostFocus),
            name: NSWindow.didResignKeyNotification, object: window)
    }

    @objc private func windowChangedScreen() {
        updateScale()
    }

    @objc private func windowLostFocus() {
        heldModifiers.removeAll()
        session?.releaseAll()
    }

    override func keyDown(with event: NSEvent) {
        guard !event.modifierFlags.contains(.command) else { return super.keyDown(with: event) }
        guard !event.isARepeat, let code = MacKeyCodes.browserCode(for: event.keyCode) else { return }
        session?.key(code: code, pressed: true)
    }

    override func keyUp(with event: NSEvent) {
        guard let code = MacKeyCodes.browserCode(for: event.keyCode) else { return }
        session?.key(code: code, pressed: false)
    }

    override func flagsChanged(with event: NSEvent) {
        for (code, isDown) in MacKeyCodes.modifiers(in: event.modifierFlags) where isDown != heldModifiers.contains(code) {
            if isDown { heldModifiers.insert(code) } else { heldModifiers.remove(code) }
            session?.key(code: code, pressed: isDown)
        }
    }
}
