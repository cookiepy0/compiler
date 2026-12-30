#include <immintrin.h>
#include <stdio.h>

__attribute__((noinline)) static void add_ymm(int *result, const int *left,
                                              const int *right) {
    const __m256i a = _mm256_loadu_si256((const __m256i *)left);
    const __m256i b = _mm256_loadu_si256((const __m256i *)right);
    _mm256_storeu_si256((__m256i *)result, _mm256_add_epi32(a, b));
}

int main(int argc, char **argv) {
    (void)argv;
    int left[8];
    int right[8];
    int result[8];
    for (unsigned i = 0; i < 8; ++i) {
        left[i] = (int)i + argc;
        right[i] = (int)(i + 1) * 10;
    }
    add_ymm(result, left, right);
    for (unsigned i = 0; i < 8; ++i) {
        printf("%s%d", i ? " " : "", result[i]);
    }
    putchar('\n');
    return 0;
}
