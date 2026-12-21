// Sort the arguments as numbers: qsort calls back through a function pointer.
// args: 30 4 15 8
#include <stdio.h>
#include <stdlib.h>

static int by_value(const void *a, const void *b) {
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

int main(int argc, char **argv) {
    int n = argc - 1;
    int *v = malloc(n * sizeof *v);
    for (int i = 0; i < n; i++)
        v[i] = atoi(argv[i + 1]);
    qsort(v, n, sizeof *v, by_value);
    for (int i = 0; i < n; i++)
        printf("%d\n", v[i]);
    free(v);
    return 0;
}
