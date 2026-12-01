/* TinyCC configuration for the StoatOS target.
 *
 * This file replaces the config.h that TinyCC's `configure` would generate.
 * It is not an upstream file. Paths are absolute VFS paths inside StoatOS.
 */
#ifndef TCC_STOATOS_CONFIG_H
#define TCC_STOATOS_CONFIG_H

#define CONFIG_TCCDIR "/usr/lib/tcc"
#define CONFIG_TCC_CRTPREFIX "/usr/lib"
#define CONFIG_TCC_LIBPATHS "{B}/lib:/usr/lib"
#define CONFIG_TCC_SYSINCLUDEPATHS "{B}/include:/usr/lib/tcc/include:/usr/include"
#define CONFIG_LDDIR "lib"
#define TCC_VERSION "0.9.27"

#endif
