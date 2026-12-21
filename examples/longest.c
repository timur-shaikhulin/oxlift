// Print the longest line of the input (K&R, 1.9): arrays that are locals
// of main, filled and copied by other functions.
// stdin: one\nthree\nfive\n
#include <stdio.h>

#define MAXLINE 1000

int get_line(char line[], int limit);
void copy(char to[], const char from[]);

int main(void) {
    int len, max = 0;
    char line[MAXLINE], longest[MAXLINE];

    while ((len = get_line(line, MAXLINE)) > 0)
        if (len > max) {
            max = len;
            copy(longest, line);
        }
    if (max > 0)
        printf("%s", longest);
    return 0;
}

// Read a line into s, return its length.
int get_line(char s[], int limit) {
    int c = 0, i;
    for (i = 0; i < limit - 1 && (c = getchar()) != EOF && c != '\n'; ++i)
        s[i] = c;
    if (c == '\n')
        s[i++] = c;
    s[i] = '\0';
    return i;
}

void copy(char to[], const char from[]) {
    int i = 0;
    while ((to[i] = from[i]) != '\0')
        ++i;
}
