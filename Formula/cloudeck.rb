# Written by .github/workflows/release.yml for every release; changes here are overwritten.
class Cloudeck < Formula
  desc "Terminal UI for AWS: browse and act on resources across services"
  homepage "https://github.com/lindritP/cloudeck"
  version "1.1.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.1.0/cloudeck-1.1.0-aarch64-apple-darwin.tar.gz"
      sha256 "9550167265d1c157add586f1a0a9b82300ce4611a0327f8a779400e397a2833d"
    end
    on_intel do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.1.0/cloudeck-1.1.0-x86_64-apple-darwin.tar.gz"
      sha256 "13f2aa55fcb0cc633c1b034713d3c468fb2eafcbb130a98ed123135aba17abf3"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.1.0/cloudeck-1.1.0-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "1c84c203162104403d528cae9e55d1f029be0a1b495a03c002472c6a0acef298"
    end
    on_intel do
      url "https://github.com/lindritP/cloudeck/releases/download/v1.1.0/cloudeck-1.1.0-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "897f837f5d4f58a23657eae2330a639c203e9292e63dc85d1a1749a8efd47560"
    end
  end

  def install
    bin.install "cloudeck"
  end

  test do
    assert_match "cloudeck #{version}", shell_output("#{bin}/cloudeck --version")
  end
end
