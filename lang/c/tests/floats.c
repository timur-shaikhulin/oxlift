/* Float classification (isnan, isinf, isfinite, isnormal, signbit, fpclassify):
   Rust's own tests for the first three, crt::ops::FpClass for the rest. */
#include <math.h>
#include <stdio.h>
int main(void) {
  volatile double v[] = {0.0, -0.0, 1.5, -1.5, 1e-310, -1e-310, INFINITY, -INFINITY, NAN};
  volatile float w[] = {0.0f, 1.5f, 1e-40f, INFINITY, NAN};
  for (int i = 0; i < 9; i++) {
    double x = v[i];
    printf("%d %d %d %d %d %d %d\n", isnan(x) != 0, isinf(x) != 0, isfinite(x) != 0, isnormal(x) != 0,
           signbit(x) != 0, fpclassify(x) == FP_SUBNORMAL, fpclassify(x) == FP_ZERO);
  }
  for (int i = 0; i < 5; i++) {
    float x = w[i];
    printf("%d %d %d %d %d\n", isnan(x) != 0, isinf(x) != 0, isfinite(x) != 0, isnormal(x) != 0,
           fpclassify(x) == FP_SUBNORMAL);
  }
  return 0;
}
