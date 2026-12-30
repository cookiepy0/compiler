#include <stdio.h>

void run_avx_kernel(float *out, const float *left, const float *right);

int main(void) {
    const float left[4] = {1.0f, 2.0f, 3.0f, 4.0f};
    const float right[8] = {2.0f, 3.0f, 4.0f, 5.0f, 6.0f, 7.0f, 8.0f, 9.0f};
    float out[4];
    run_avx_kernel(out, left, right);
    printf("%.1f %.1f %.1f %.1f\n", out[0], out[1], out[2], out[3]);
    return 0;
}
