/* Hand-written for Silberling (replaces meson's configure_file, see PINNED.md).
 * Built by rust/silberling-core/build.rs with the `cc` crate for Android (arm64-v8a, x86_64)
 * and the Linux host (tests). No libdvdcss: dvd_input.c tries to dlopen "libdvdcss.so.2",
 * which does not exist in the APK, and falls back to our stream callbacks, which already
 * deliver descrambled sectors. */
#define PACKAGE_VERSION "7.1.1"
#define UNUSED __attribute__((unused))
#define HAVE_DLFCN_H 1
#define HAVE_STRERROR_R 1
