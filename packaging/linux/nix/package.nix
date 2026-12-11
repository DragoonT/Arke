# Template for a community Nix package of Arke: the release tarball, its programs patched to find
# their libraries in the Nix store. Arke doesn't publish to nixpkgs itself.
#
#   nix-build -E 'with import <nixpkgs> {}; callPackage ./package.nix {}'
#
# For a new release: set version and the hash (`nix-prefetch-url <the tarball's URL>`). An Arke in
# the Nix store leaves its updates to Nix (crates/app/src/update.rs), so it needs no packaged-by
# file. `src` can be overridden with a local tarball to try a build.
{
  lib,
  stdenv,
  fetchurl,
  autoPatchelfHook,
  makeWrapper,
  libxkbcommon,
  libxcb,
  wayland,
  vulkan-loader,
  libGL,
  gst_all_1,
}:

stdenv.mkDerivation (finalAttrs: {
  pname = "arke";
  version = "0.13.0";

  src = fetchurl {
    url = "https://github.com/Koimsurai/Arke/releases/download/v${finalAttrs.version}/arke-${finalAttrs.version}-linux-${stdenv.hostPlatform.parsed.cpu.name}.tar.gz";
    hash = lib.fakeHash;
  };

  nativeBuildInputs = [
    autoPatchelfHook
    makeWrapper
  ];

  # What the programs link to: Arke itself, and Quick Look's video player (GStreamer).
  buildInputs = [
    stdenv.cc.cc.lib
    libxkbcommon
    libxcb
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
  ];

  # What Arke loads when it runs: Wayland, Vulkan, and EGL where Vulkan is missing.
  runtimeDependencies = [
    wayland
    vulkan-loader
    libGL
  ];

  sourceRoot = "arke.app";
  dontBuild = true;

  installPhase = ''
    runHook preInstall
    mkdir -p $out
    cp -r bin share $out/
    # Quick Look's video player finds GStreamer's plugins through this.
    wrapProgram $out/bin/arke-video-host \
      --prefix GST_PLUGIN_SYSTEM_PATH_1_0 : "${
        lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" [
          gst_all_1.gst-plugins-base
          gst_all_1.gst-plugins-good
          gst_all_1.gst-libav
        ]
      }"
    runHook postInstall
  '';

  meta = {
    description = "A file manager that never freezes";
    homepage = "https://github.com/Koimsurai/Arke";
    license = lib.licenses.agpl3Only;
    mainProgram = "arke";
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
  };
})
