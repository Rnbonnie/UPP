{
  description = "UPP (Universal Proton Platform): run UWP and PC GDK applications on Linux x86-64";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # TuxCity crates referenced from Cargo.toml as ../furry_femboy. Keep the revision
    # in sync with tools/setup-deps.sh.
    furry-femboy = {
      url = "git+https://git.tatar/marwy/furry_femboy.git?ref=v2-arch&rev=56a8ed30cdc462e36ddc7320ea57d51863a1fac1";
      flake = false;
    };
    # Downloads free Microsoft Store apps for `upp search`, `upp install` and
    # `upp run <ProductId>`; installed together with upp as the `w4t` command.
    winget4tux = {
      url = "git+https://git.tatar/rnoobb/winget4tux?ref=main&rev=b1223b45f42a60dde2b95a47ee08f64182529fec";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, furry-femboy, winget4tux }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      lib = pkgs.lib;
      # Renamed out of the deprecated xorg set in newer nixpkgs.
      libx11 = pkgs.libx11 or pkgs.xorg.libX11;
      xvfb = pkgs.xvfb or pkgs.xorg.xvfb;

      # Loaded with dlopen at run time: audio (TuxCity WASAPI output), Vulkan, X11.
      runtimeLibs = (with pkgs; [
        wayland
        libxkbcommon
        vulkan-loader
        libpulseaudio
        alsa-lib
        libopus
        zlib
      ]) ++ [ libx11 ];
      libX11 = "${libx11}/lib/libX11.so.6";
      w4t = winget4tux.packages.${system}.winget4tux;

      # Cargo.toml expects TuxCity next to the repository, as in a local checkout.
      source = pkgs.runCommand "upp-source" { } ''
        mkdir -p $out
        cp -r ${furry-femboy} $out/furry_femboy
        cp -r ${self} $out/UPP
      '';

      upp-host = pkgs.rustPlatform.buildRustPackage {
        pname = "upp-host";
        version = "0.1.0";
        src = source;
        sourceRoot = "upp-source/UPP";
        cargoLock = {
          lockFile = ./Cargo.lock;
          # Git dependency of TuxCity (scarlett-d3d12x).
          outputHashes."bcpack-rs-0.2.0" = "sha256-3QVRhvCJ6DeQ0V5vMr506gOSgcMM7h2iZzYxLeOLrKE=";
        };
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = with pkgs; [ wayland libxkbcommon vulkan-headers vulkan-loader zlib ];
        # Unit tests only; the PE integration tests need mingw and a display (see devShell).
        doCheck = true;
        meta = {
          description = "PE64 host of UPP";
          platforms = [ system ];
          mainProgram = "upp-host";
        };
      };

      upp = pkgs.stdenvNoCC.mkDerivation {
        pname = "upp";
        version = "0.1.0";
        src = self;
        nativeBuildInputs = [ pkgs.makeWrapper ];
        buildInputs = [ pkgs.python3 ];
        dontBuild = true;
        passthru = { inherit upp-host; winget4tux = w4t; };
        installPhase = ''
          runHook preInstall
          install -Dm755 upp $out/libexec/upp/upp
          patchShebangs $out/libexec/upp/upp
          makeWrapper $out/libexec/upp/upp $out/bin/upp \
            --set UPP_HOST ${upp-host}/bin/upp-host \
            --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath runtimeLibs} \
            --set-default UPP_LIBX11 ${libX11} \
            --set-default UPP_WINGET4TUX ${w4t}/libexec/winget4tux \
            --prefix PATH : ${w4t}/bin
          ln -s ${w4t}/bin/w4t $out/bin/w4t
          runHook postInstall
        '';
        meta = {
          description = "Run UWP and PC GDK applications on Linux";
          platforms = [ system ];
          mainProgram = "upp";
        };
      };
    in
    {
      packages.${system} = {
        default = upp;
        inherit upp upp-host;
        winget4tux = w4t;
      };

      apps.${system}.default = {
        type = "app";
        program = "${upp}/bin/upp";
      };

      checks.${system} = {
        inherit upp-host;
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = with pkgs; [
          rustc
          cargo
          clippy
          rustfmt
          pkg-config
          python3
          wayland
          libxkbcommon
          vulkan-headers
          vulkan-loader
          vulkan-tools
          zlib
          # Test programs: mingw C compiler and lld-link.
          pkgsCross.mingw-msvcrt-x86_64.stdenv.cc
          lld
          # Display servers for the window tests.
          weston
          w4t
          # tools/fetch-dxvk.sh
          curl
          zstd
        ] ++ [ xvfb ];
        LD_LIBRARY_PATH = lib.makeLibraryPath runtimeLibs;
        UPP_LIBX11 = libX11;
        # Mesa's lavapipe lets tests/test_graphics.py run without a GPU.
        shellHook = ''
          export XDG_DATA_DIRS="${pkgs.mesa}/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
          if [ ! -d ../furry_femboy ]; then
            echo "upp: ../furry_femboy is missing; run ./tools/setup-deps.sh" >&2
          fi
        '';
      };
    };
}
