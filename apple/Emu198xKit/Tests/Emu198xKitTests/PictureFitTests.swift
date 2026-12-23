import CoreGraphics
import Emu198xKit
import Testing

/// The integer cases are the desktop host's, from `viewport_for`'s tests in
/// `emu198x-native-video`, so the hosts agree on where the picture goes.
struct PictureFitTests {
    private func area(_ width: Double, _ height: Double, source: (Double, Double),
                      aspect: Double = 1, integer: Bool = true) -> CGRect {
        PictureFit.area(source: CGSize(width: source.0, height: source.1), pixelAspect: aspect,
                        in: CGSize(width: width, height: height), integerScale: integer)
    }

    @Test func anIntegerScaleIsCentredWithBars() {
        #expect(area(800, 600, source: (160, 144)) == CGRect(x: 80, y: 12, width: 640, height: 576))
    }

    @Test func anIntegerScaleFollowsThePixelAspect() {
        #expect(area(800, 600, source: (160, 192), aspect: 1.6)
            == CGRect(x: 16, y: 12, width: 768, height: 576))
    }

    @Test func aRoundedWidthDoesNotLoseAScaleStep() {
        for (width, height, aspect, scale, drawableWidth) in [
            (352.0, 296.0, 1.054_945_1, 4.0, 1485.0),
            (416, 312, 0.936_898_05, 3, 1169),
            (256, 240, 1.142_860_4, 4, 1170),
        ] {
            let drawableHeight = height * scale
            #expect(area(drawableWidth, drawableHeight, source: (width, height), aspect: aspect)
                == CGRect(x: 0, y: 0, width: drawableWidth, height: drawableHeight))
            // A genuinely narrower drawable still takes the smaller scale.
            let narrower = area(drawableWidth - 2, drawableHeight, source: (width, height), aspect: aspect)
            #expect(narrower.height == CGFloat(height * (scale - 1)))
        }
    }

    /// A window sized for a scale shows the picture at that scale, on
    /// ordinary and Retina displays.
    @Test(arguments: PictureFit.windowScales, [1.0, 2.0])
    func aWindowSizedForAScaleShowsIt(scale: Int, backing: Double) {
        for (width, height, aspect) in [(352.0, 296.0, 1.054_945_1), (416, 312, 0.936_898_05), (256, 240, 1.142_860_4)] {
            let size = PictureFit.windowSize(
                source: CGSize(width: width, height: height), pixelAspect: aspect, scale: scale)
            #expect(size.width - width * aspect * Double(scale) < 1)
            let shown = area(size.width * backing, size.height * backing, source: (width, height), aspect: aspect)
            #expect(shown.height == CGFloat(height * Double(scale) * backing))
        }
    }

    @Test func belowOneTimesAnIntegerScaleFallsBackToAFractionalFit() {
        #expect(area(80, 80, source: (160, 144)) == CGRect(x: 0, y: 4, width: 80, height: 72))
    }

    @Test func aSpectrumAtAbout2Point6TimesDropsTo2Times() {
        let integer = area(977, 770, source: (352, 296), aspect: 1.054_945_1)
        #expect(integer == CGRect(x: 117, y: 89, width: 743, height: 592))
        // The fractional fit keeps this host's whole-pixel rounding down.
        let fractional = area(977, 770, source: (352, 296), aspect: 1.054_945_1, integer: false)
        #expect(fractional == CGRect(x: 6, y: 0, width: 965, height: 770))
    }
}
