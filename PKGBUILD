# Maintainer: blvcksyxx
if [[ -n ${BOOT4BITCH_RELEASE_TAG:-} ]]; then
  pkgname=boot4bitch
  pkgver=${BOOT4BITCH_RELEASE_TAG#v}
  pkgver=${pkgver//-/_}
  source=("boot4bitch::git+https://github.com/blvcksyxx/boot4bitch.git#tag=${BOOT4BITCH_RELEASE_TAG}")
else
  pkgname=boot4bitch-git
  pkgver=1.0.0.r1.g1ed37d8
  source=("boot4bitch::git+https://github.com/blvcksyxx/boot4bitch.git")
fi
pkgrel=1
pkgdesc='Safety-first bootable USB creator built with Rust, Tauri, and Svelte'
arch=('x86_64')
url='https://github.com/blvcksyxx/boot4bitch'
license=('MIT')
if [[ -z ${BOOT4BITCH_RELEASE_TAG:-} ]]; then
  provides=('boot4bitch')
  conflicts=('boot4bitch')
fi
depends=('webkit2gtk-4.1' 'gtk3' 'libayatana-appindicator' 'polkit')
makedepends=('git' 'rust' 'npm' 'nodejs' 'pkgconf' 'librsvg' 'openssl')
sha256sums=('SKIP')

pkgver() {
  cd "$srcdir/boot4bitch"
  if [[ -n ${BOOT4BITCH_RELEASE_TAG:-} ]]; then
    printf '%s' "${BOOT4BITCH_RELEASE_TAG#v}" | tr '-' '_'
  else
    printf '1.0.0.r%s.g%s' "$(git rev-list --count HEAD)" "$(git rev-parse --short HEAD)"
  fi
}

build() {
  cd "$srcdir/boot4bitch"
  npm ci
  npm run build
  # GCC LTO objects from makepkg's CFLAGS cannot be linked by rustc's lld,
  # which the ring C build uses for its static crypto library.
  CFLAGS="${CFLAGS//-flto=auto/} -fno-lto" cargo build --release --locked --bin boot4bitch
}

package() {
  cd "$srcdir/boot4bitch"
  install -Dm755 target/release/boot4bitch "$pkgdir/usr/bin/boot4bitch"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 packaging/arch/boot4bitch.desktop "$pkgdir/usr/share/applications/boot4bitch.desktop"
  install -Dm644 public/assets/icon-small.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/boot4bitch.svg"
}
