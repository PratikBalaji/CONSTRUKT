# Counter design notes

The counter is two bits wide and counts up on every rising clock edge.

## Reset

Pulling rst_n low clears both flip-flops immediately, without waiting for
the clock. The outputs read zero until rst_n is released.

## Timing

The design is meant for a 50 MHz clock. The XOR gate on the second bit is
the longest path.
