// Reverse each argument in place: bytes of a string read and written by index.
// args: hello oxlift
#include <stdio.h>
#include <string.h>

void reverse(char *s) {
    size_t i = 0, j = strlen(s);
    while (i < j) {
        char c = s[i];
        s[i++] = s[--j];
        s[j] = c;
    }
}

int main(int argc, char **argv) {
    for (int i = 1; i < argc; i++) {
        reverse(argv[i]);
        puts(argv[i]);
    }
    return 0;
}
