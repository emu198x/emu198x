import CoreGraphics

/// Where the machine's picture goes in a drawable, in the drawable's pixels.
public enum PictureFit {
    /// The scales every host's View menu offers, `SCALE_OPTIONS` in
    /// `emu198x-ui`.
    public static let windowScales = [1, 2, 3, 4]

    /// The size, in points, that shows a `source`-sized frame at `scale`.
    ///
    /// The width follows the pixel aspect and is rounded up: a window a
    /// fraction too narrow would drop the picture to the next scale down.
    public static func windowSize(source: CGSize, pixelAspect: Double, scale: Int) -> CGSize {
        let aspect = pixelAspect > 0 ? pixelAspect : 1
        return CGSize(width: (source.width * aspect * Double(scale)).rounded(.up),
                      height: source.height * Double(scale))
    }

    /// The picture's rectangle for a `source`-sized frame whose pixels are
    /// `pixelAspect` times as wide as they are tall, centred in `drawable`.
    ///
    /// With `integerScale`, the picture's height is the largest whole-number
    /// multiple of the source's that fits, and its width follows the pixel
    /// aspect, with black bars around it. This is the desktop host's rule
    /// (`viewport_for` in `emu198x-native-video`), including its half-pixel
    /// allowance: a drawable whose aspect-corrected width was rounded to
    /// whole pixels keeps its scale step. When even 1× does not fit, or
    /// without `integerScale`, the picture is the largest whole-pixel
    /// rectangle of its displayed shape that fits.
    public static func area(
        source: CGSize, pixelAspect: Double, in drawable: CGSize, integerScale: Bool
    ) -> CGRect {
        guard source.width > 0, source.height > 0 else { return .zero }
        let aspect = pixelAspect > 0 ? pixelAspect : 1
        let shown = CGSize(width: source.width * aspect, height: source.height)
        let whole = integerScale
            ? min(((drawable.width + 0.5) / shown.width).rounded(.down),
                  (drawable.height / shown.height).rounded(.down))
            : 0
        let size: CGSize
        if whole >= 1 {
            size = CGSize(width: min((shown.width * whole).rounded(), drawable.width),
                          height: min((shown.height * whole).rounded(), drawable.height))
        } else {
            let scale = min(drawable.width / shown.width, drawable.height / shown.height)
            size = CGSize(width: (shown.width * scale).rounded(.down),
                          height: (shown.height * scale).rounded(.down))
        }
        return CGRect(
            x: ((drawable.width - size.width) / 2).rounded(.down),
            y: ((drawable.height - size.height) / 2).rounded(.down),
            width: size.width, height: size.height)
    }
}
