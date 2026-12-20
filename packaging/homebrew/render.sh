#!/usr/bin/env bash
# Render the Homebrew formula (CLI) and cask (app) for a release into a tap checkout.
#   packaging/homebrew/render.sh 0.2.0 dist/ path/to/homebrew-tap
# dist/ must hold the release archives (their SHA-256 is computed here).
set -euo pipefail
VERSION="$1"; DIST="$2"; TAP="$3"
sha() { shasum -a 256 "$DIST/$1" | cut -d' ' -f1; }
BASE="https://github.com/drakeg/frameferry/releases/download/v$VERSION"
mkdir -p "$TAP/Formula" "$TAP/Casks"
cat > "$TAP/Formula/frameferry.rb" <<RB
class Frameferry < Formula
  desc "Pull iPhone/iPad/Photos media and convert it into editor-friendly files"
  homepage "https://github.com/drakeg/frameferry"
  version "$VERSION"
  license "MIT"

  on_macos do
    url "$BASE/frameferry-$VERSION-macos-universal.tar.gz"
    sha256 "$(sha "frameferry-$VERSION-macos-universal.tar.gz")"
  end
  on_linux do
    on_intel do
      url "$BASE/frameferry-$VERSION-linux-x86_64.tar.gz"
      sha256 "$(sha "frameferry-$VERSION-linux-x86_64.tar.gz")"
    end
    on_arm do
      url "$BASE/frameferry-$VERSION-linux-aarch64.tar.gz"
      sha256 "$(sha "frameferry-$VERSION-linux-aarch64.tar.gz")"
    end
  end

  depends_on "ffmpeg"
  depends_on "exiftool"
  on_linux do
    depends_on "libheif"
  end

  def install
    bin.install "frameferry"
  end

  def caveats
    <<~EOS
      For iPhone/iPad over USB also install gphoto2 or ifuse (libimobiledevice).
      Run "frameferry doctor" to check your setup.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/frameferry --version")
  end
end
RB
cat > "$TAP/Casks/frameferry.rb" <<RB
cask "frameferry" do
  version "$VERSION"
  sha256 "$(sha "FrameFerry-$VERSION-macos.zip")"

  url "$BASE/FrameFerry-$VERSION-macos.zip"
  name "FrameFerry"
  desc "Drag photos and videos from Photos or an iPhone and get editor-friendly files"
  homepage "https://github.com/drakeg/frameferry"

  depends_on macos: ">= :big_sur"
  depends_on formula: "ffmpeg"
  depends_on formula: "exiftool"

  app "FrameFerry.app"
  binary "#{appdir}/FrameFerry.app/Contents/Resources/bin/frameferry"

  zap trash: "~/Library/Saved Application State/com.madmallard.frameferry.savedState"
end
RB
echo "rendered formula + cask for $VERSION in $TAP"
