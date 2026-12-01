/*
 * The two UChar helpers ubidi needs from ICU's string module.
 *
 * ICU's ustring.cpp carries the whole UnicodeString implementation; StoatOS
 * only needs a length and a bounded terminator here, so these two entry points
 * are written against the public ICU contract instead of pulling in a C++ string
 * library for two loops. They use ICU's versioned names because ubidi.c is
 * compiled against ICU 58 headers.
 */

#include <stdint.h>

#include <unicode/utypes.h>
#include <unicode/ustring.h>

int32_t u_strlen_58(const UChar *s)
{
    int32_t length = 0;
    if (!s) {
        return 0;
    }
    while (s[length] != 0) {
        length++;
    }
    return length;
}

int32_t u_terminateUChars_58(UChar *dest, int32_t capacity, int32_t length, UErrorCode *pErrorCode)
{
    if (pErrorCode && U_FAILURE(*pErrorCode)) {
        return 0;
    }
    if (!dest || capacity < 0 || length < 0) {
        if (pErrorCode) {
            *pErrorCode = U_ILLEGAL_ARGUMENT_ERROR;
        }
        return 0;
    }
    if (length < capacity) {
        dest[length] = 0;
        return length;
    }
    if (pErrorCode) {
        *pErrorCode = U_BUFFER_OVERFLOW_ERROR;
    }
    return capacity;
}
