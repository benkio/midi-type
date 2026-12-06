{ pkgs ? import <nixpkgs> { } }:

let
  runtimeLibs = [ pkgs.alsa-lib ];
  isLinux = pkgs.stdenv.hostPlatform.isLinux;
in
pkgs.mkShell {
  packages = [
    pkgs.rustc
    pkgs.cargo
    pkgs.rustfmt
    pkgs.clippy
    pkgs.pkg-config
    pkgs.rust-analyzer
  ] ++ pkgs.lib.optionals isLinux runtimeLibs;

  # Helps ALSA linking on NixOS/Linux. Not needed on macOS (CoreMIDI is a system framework).
  LD_LIBRARY_PATH = pkgs.lib.optionalString isLinux (pkgs.lib.makeLibraryPath runtimeLibs);

  shellHook = ''
    echo "midi-type dev shell"
    echo "  cargo run -- --list"
    echo "  cargo run -- --learn --port \"AeroBand Midi\""
    echo "  cargo run -- --config ./mapping.example.json"
  '';
}
