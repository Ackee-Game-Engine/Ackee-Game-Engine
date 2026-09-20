/* SplitMix64's finalising mix: a counter in, a well-spread 64-bit value out.
 *
 * Every step is on `unsigned long long`, whose wrapping is defined by the C standard, so
 * the same counter gives the same vault on every platform the sample runs on. Signed
 * overflow would not be: that is the reason for the casts. */
long long draw(long long counter, long long vaults) {
    if (vaults <= 0) {
        return 0;
    }
    unsigned long long x = (unsigned long long)counter + 0x9E3779B97F4A7C15ull;
    x ^= x >> 30;
    x *= 0xBF58476D1CE4E5B9ull;
    x ^= x >> 27;
    x *= 0x94D049BB133111EBull;
    x ^= x >> 31;
    /* The high bits, not the low ones. Sequential counters leave short-range structure in
     * the bottom of the word -- taking `x % vaults` straight off it opened the same vault
     * three times running at the start of a run, which looks like a bug to a player. */
    return (long long)((x >> 33) % (unsigned long long)vaults);
}
