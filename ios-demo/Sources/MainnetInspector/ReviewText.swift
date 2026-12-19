import SwiftUI
import UIKit

/// Allow selection of the exact source string. SwiftUI can insert visual
/// hyphens inside long public keys, particularly at accessibility sizes.
struct ReviewText: UIViewRepresentable {
    let value: String
    var style: UIFont.TextStyle = .caption1
    var monospaced = true
    var secondary = false

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.adjustsFontForContentSizeCategory = true
        view.isEditable = false
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        let font = UIFont.preferredFont(forTextStyle: style, compatibleWith: view.traitCollection)
        let paragraph = NSMutableParagraphStyle()
        let longIdentifier = value.split(whereSeparator: \.isWhitespace).contains { $0.count >= 32 }
        paragraph.lineBreakMode = monospaced || longIdentifier ? .byCharWrapping : .byWordWrapping
        view.attributedText = NSAttributedString(string: value, attributes: [
            .paragraphStyle: paragraph,
            .font: monospaced ? UIFont.monospacedSystemFont(ofSize: font.pointSize, weight: .regular) : font,
            .foregroundColor: secondary ? UIColor.secondaryLabel : UIColor.label,
        ])
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        return uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
    }
}
