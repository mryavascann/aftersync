/* Writes numbered records to a disk. Each is written and flushed, and only when the disk has confirmed both does the next one
 * follow. Says every number it had confirmed; and later, which records are there: every stretch of them, first and last, and then
 * the first that is missing, the last that is there, and how many are.
 *   ordered write DEVICE ROUND RECORDS
 *   ordered read DEVICE ROUND RECORDS
 * A disk that lost its last writes has the first records and not the last ones. One that has a later record and not an earlier
 * one is a disk that never was: a flush came between the two. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum { RECORD = 64 << 10, WORDS = RECORD / 8 };

int main(int arguments, char **given)
{
	if (arguments != 5)
		return 2;
	int writes = !strcmp(given[1], "write");
	int disk = open(given[2], O_DIRECT | (writes ? O_WRONLY | O_DSYNC : O_RDONLY));
	uint64_t round = strtoull(given[3], 0, 10), records = strtoull(given[4], 0, 10), *record;
	if (disk < 0 || posix_memalign((void **)&record, 4096, RECORD))
		return perror(given[2]), 1;
	setvbuf(stdout, 0, _IOLBF, 0);
	long long first_missing = -1, last_there = -1, there = 0;
	for (uint64_t n = 0; n < records; n++) {
		if (writes) {
			for (int i = 0; i < WORDS; i++)
				record[i] = i % 2 ? n : round;
			if (pwrite(disk, record, RECORD, n * RECORD) != RECORD)
				return perror("write"), 1;
			printf("%llu\n", (unsigned long long)n);
			continue;
		}
		if (pread(disk, record, RECORD, n * RECORD) != RECORD)
			return perror("read"), 1;
		int whole = 1;
		for (int i = 0; i < WORDS; i++)
			whole &= record[i] == (i % 2 ? n : round);
		if (!whole && first_missing < 0)
			first_missing = n;
		if (!whole)
			continue;
		if (last_there != (long long)n - 1 || !there) {
			if (there)
				printf("%lld\n", last_there);
			printf("%llu ", (unsigned long long)n);
		}
		last_there = n, there++;
	}
	if (there)
		printf("%lld\n", last_there);
	if (!writes)
		printf("%lld %lld %lld\n", first_missing, last_there, there);
	return 0;
}
