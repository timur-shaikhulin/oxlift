// A bug: split "key:value" at the colon, forgetting that there may be none.
// Then strchr returns NULL and the program writes through it. The C build
// is killed by the system (at best); the Rust stops with a panic that says
// which access it was.
// args: no-colon-here
// differs: the C build is killed by a signal, the Rust panics
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc < 2)
        return 2;
    char *colon = strchr(argv[1], ':');
    *colon = '\0';
    printf("key %s, value %s\n", argv[1], colon + 1);
    return 0;
}
