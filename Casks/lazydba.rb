cask "lazydba" do
  version "0.1.0"

  on_arm do
    # Update with SHA-256 from SHA256SUMS-macos-arm64.txt on each release
    sha256 :no_check
    url "https://github.com/zxp841103-design/LazyDBA/releases/download/v#{version}/LazyDBA_#{version}_aarch64.dmg"
  end

  on_intel do
    # Update with SHA-256 from SHA256SUMS-macos-x64.txt on each release
    sha256 :no_check
    url "https://github.com/zxp841103-design/LazyDBA/releases/download/v#{version}/LazyDBA_#{version}_x64.dmg"
  end

  name "LazyDBA"
  desc "Lightweight cross-platform desktop database client (懒人DBA)"
  homepage "https://github.com/zxp841103-design/LazyDBA"

  app "LazyDBA.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-cr", "#{appdir}/LazyDBA.app"],
                   sudo: false
  end

  zap trash: [
    "~/Library/Application Support/com.lazydba.desktop",
  ]

  caveats <<~EOS
    LazyDBA community builds are currently unsigned.
    If macOS Gatekeeper still blocks first launch, run:
      xattr -cr "#{appdir}/LazyDBA.app"
  EOS
end
