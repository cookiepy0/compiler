#include <immintrin.h>

__attribute__((noinline)) static void avx_kernel(float *out, const float *left,
                                                  const float *right) {
    __asm__ volatile("vmovups (%0), %%xmm1\n\t"
                     "vaddps 16(%1), %%xmm1, %%xmm0\n\t"
                     "vmulps %%xmm0, %%xmm0, %%xmm0\n\t"
                     "vmovups %%xmm0, (%2)"
                     :
                     : "r"(left), "r"(right), "r"(out)
                     : "xmm0", "xmm1", "memory");
}

void run_avx_kernel(float *out, const float *left, const float *right) {
    avx_kernel(out, left, right);
}
