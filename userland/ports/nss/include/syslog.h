/* StoatOS has no syslog service. NSS's SSL session-cache source includes the
 * header on Unix but does not use it unless its private debug build is enabled;
 * this declaration-only shim keeps the upstream source unmodified. */
#ifndef STOATOS_SYSLOG_H
#define STOATOS_SYSLOG_H

#define LOG_EMERG 0
#define LOG_ALERT 1
#define LOG_CRIT 2
#define LOG_ERR 3
#define LOG_WARNING 4
#define LOG_NOTICE 5
#define LOG_INFO 6
#define LOG_DEBUG 7

#ifdef __cplusplus
extern "C" {
#endif

void openlog(const char *ident, int option, int facility);
void closelog(void);
void syslog(int priority, const char *format, ...);

#ifdef __cplusplus
}
#endif

#endif
