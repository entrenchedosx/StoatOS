/* StoatOS replacement for the two internal musl headers the math sources use. */
#ifndef STOAT_LIBM_FEATURES_H
#define STOAT_LIBM_FEATURES_H
#define weak __attribute__((__weak__))
#define hidden __attribute__((__visibility__("hidden")))
#define weak_alias(old, new) extern __typeof(old) new __attribute__((__weak__, __alias__(#old)))
#endif
