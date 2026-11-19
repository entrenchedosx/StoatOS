/* Built but deliberately not installed in the guest image: a dynamically
 * linked executable that depends on it must fail cleanly in the interpreter. */
int missing_function(void)
{
    return 1;
}
