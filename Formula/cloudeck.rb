# Written by .github/workflows/release.yml for every release; changes here are overwritten.
class Cloudeck < Formula
  desc "Terminal UI for AWS: browse and act on resources across services"
  homepage "https://github.com/lindritP/cloudeck"
  version "1.0.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.0.0/cloudeck-1.0.0-aarch64-apple-darwin.tar.gz"
      sha256 "f50881ddc96c00e9aee7fc7c7c873248b02cb7c5b89991e1153f8214ad061897"
    end
    on_intel do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.0.0/cloudeck-1.0.0-x86_64-apple-darwin.tar.gz"
      sha256 "8262e22ed2c8bea280d2c87f6993f427602ff14e7186110ded92ece8006c82a0"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.0.0/cloudeck-1.0.0-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "40fb717f194c6e553cd2b066a57d0f4dc4d4c6ee32b1d6e10f8baccee73804c5"
    end
    on_intel do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.0.0/cloudeck-1.0.0-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "dcc02e7309612c168f236928695d89a4cdd72932c8101b77a72598848d6a631f"
    end
  end

  def install
    bin.install "cloudeck"
  end

  test do
    assert_match "cloudeck #{version}", shell_output("#{bin}/cloudeck --version")
  end
end
