#ifndef TIGEROS_LINK_H
#define TIGEROS_LINK_H

#include <elf.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* One loaded object, as reported by dl_iterate_phdr. The layout and the
 * callback contract follow the System V/glibc interface: the unwinder expects
 * `dlpi_addr + p_vaddr` to give the runtime address of every PT_LOAD and the
 * PT_GNU_EH_FRAME segment. */
struct dl_phdr_info {
    Elf64_Addr dlpi_addr;
    const char *dlpi_name;
    const Elf64_Phdr *dlpi_phdr;
    Elf64_Half dlpi_phnum;
    /* glibc extensions: object-add/remove generation counters. TigerOS never
     * unloads an object that another object depends on, but it does unload
     * dlclose'd top-level objects, so these change. */
    unsigned long long dlpi_adds;
    unsigned long long dlpi_subs;
    size_t dlpi_tls_modid;
    void *dlpi_tls_data;
};

int dl_iterate_phdr(int (*callback)(struct dl_phdr_info *, size_t, void *), void *data);

#ifdef __cplusplus
}
#endif

#endif
