cask "cleardiff" do
  arch arm: "arm64", intel: "x64"

  version "1.13.0"
  # Replace sha256 values with the published digests from:
  # https://fwpt.cn/downloads/cleardiff/SHA256SUMS.txt
  sha256 arm:   "0000000000000000000000000000000000000000000000000000000000000000",
         intel: "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://fwpt.cn/downloads/cleardiff/ClearDiff-#{version}-macos-#{arch}.dmg"
  name "ClearDiff"
  name "明镜比对"
  desc "Offline file, folder, table, database, hex, picture, video, registry, and Git compare & merge suite"
  homepage "https://fwpt.cn/cleardiff.html"

  livecheck do
    url "https://fwpt.cn/downloads/cleardiff/latest.json"
    strategy :json do |json|
      json["version"]
    end
  end

  depends_on macos: ">= :big_sur"

  app "ClearDiff.app"
  binary "#{appdir}/ClearDiff.app/Contents/MacOS/ClearDiff", target: "cleardiff"

  zap trash: [
    "~/Library/Application Support/cn.fwpt.cleardiff",
    "~/Library/Caches/cn.fwpt.cleardiff",
    "~/Library/Preferences/cn.fwpt.cleardiff.plist",
    "~/Library/Saved Application State/cn.fwpt.cleardiff.savedState",
  ]
end
