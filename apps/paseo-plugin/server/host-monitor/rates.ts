const MIB = 1024 * 1024;

/** Converts monotonic byte counters into MiB/s without extrapolating across device or counter resets. */
export class ByteCounterRate {
  private previous: { bytes: number; at: number; key: string } | null = null;

  sample(key: string, bytes: number | null | undefined, at: number, maxGapMs = 30_000): number | null {
    // A missing counter is not zero and must not bridge a gap or a device switch.
    if (bytes === null || bytes === undefined) {
      this.previous = null;
      return null;
    }
    if (!this.previous || this.previous.key !== key) {
      this.previous = { bytes, at, key };
      return null;
    }
    const gap = at - this.previous.at;
    if (gap > maxGapMs || gap <= 0) {
      this.previous = { bytes, at, key };
      return null;
    }
    const delta = bytes - this.previous.bytes;
    if (delta < 0) {
      this.previous = { bytes, at, key };
      return null;
    }
    const seconds = gap / 1000;
    const rate = delta / seconds / MIB;
    this.previous = { bytes, at, key };
    return rate;
  }

  reset(): void {
    this.previous = null;
  }
}
