AOM v6 kernel=420 reset=372 vector=340 user=356 entry=340 nested=192
0000 47fc0020 subi sp, sp, #32
0004 87bc0018 st lr, [sp + 24]
0008 877c0010 st fp, [sp + 16]
000c 437c0010 addi fp, sp, #16
0010 8437fff8 st r0, [fp + -8]
0014 4137fff8 addi r4, fp, #-8
0018 81100000 ld r4, [r4 + 0]
001c 47fc0008 subi sp, sp, #8
0020 853c0000 st r4, [sp + 0]
0024 59000028 movi r4, #40
0028 817c0000 ld r5, [sp + 0]
002c 43fc0008 addi sp, sp, #8
0030 24150000 cmp r5, r4
0034 59000000 movi r4, #0
0038 c0400002 bne 2
003c 59000001 movi r4, #1
0040 54100000 cmpi r4, #0
0044 59000000 movi r4, #0
0048 c0000002 beq 2
004c 59000001 movi r4, #1
0050 54100000 cmpi r4, #0
0054 c000000f beq 15
0058 4137fff8 addi r4, fp, #-8
005c 81100000 ld r4, [r4 + 0]
0060 47fc0008 subi sp, sp, #8
0064 853c0000 st r4, [sp + 0]
0068 59000001 movi r4, #1
006c 817c0000 ld r5, [sp + 0]
0070 43fc0008 addi sp, sp, #8
0074 61150000 addv r4, r5, r4
0078 28100000 mov r0, r4
007c 83b40008 ld lr, [fp + 8]
0080 81740000 ld r5, [fp + 0]
0084 43f40010 addi sp, fp, #16
0088 2b540000 mov fp, r5
008c e0000000 ret
0090 59000000 movi r4, #0
0094 28100000 mov r0, r4
0098 83b40008 ld lr, [fp + 8]
009c 81740000 ld r5, [fp + 0]
00a0 43f40010 addi sp, fp, #16
00a4 2b540000 mov fp, r5
00a8 e0000000 ret
00ac 83b40008 ld lr, [fp + 8]
00b0 81740000 ld r5, [fp + 0]
00b4 43f40010 addi sp, fp, #16
00b8 2b540000 mov fp, r5
00bc e0000000 ret
00c0 47fc0030 subi sp, sp, #48
00c4 87bc0028 st lr, [sp + 40]
00c8 877c0020 st fp, [sp + 32]
00cc 437c0020 addi fp, sp, #32
00d0 8437fff8 st r0, [fp + -8]
00d4 59000001 movi r4, #1
00d8 8537fff0 st r4, [fp + -16]
00dc 4137fff8 addi r4, fp, #-8
00e0 81100000 ld r4, [r4 + 0]
00e4 47fc0008 subi sp, sp, #8
00e8 853c0000 st r4, [sp + 0]
00ec 2abc0000 mov r10, sp
00f0 803c0000 ld r0, [sp + 0]
00f4 c83fffc3 call -61
00f8 43fc0008 addi sp, sp, #8
00fc 29000000 mov r4, r0
0100 8537ffe8 st r4, [fp + -24]
0104 4137ffe8 addi r4, fp, #-24
0108 81100000 ld r4, [r4 + 0]
010c 47fc0008 subi sp, sp, #8
0110 853c0000 st r4, [sp + 0]
0114 4137fff0 addi r4, fp, #-16
0118 81100000 ld r4, [r4 + 0]
011c 817c0000 ld r5, [sp + 0]
0120 43fc0008 addi sp, sp, #8
0124 61150000 addv r4, r5, r4
0128 28100000 mov r0, r4
012c 83b40008 ld lr, [fp + 8]
0130 81740000 ld r5, [fp + 0]
0134 43f40010 addi sp, fp, #16
0138 2b540000 mov fp, r5
013c e0000000 ret
0140 83b40008 ld lr, [fp + 8]
0144 81740000 ld r5, [fp + 0]
0148 43f40010 addi sp, fp, #16
014c 2b540000 mov fp, r5
0150 e0000000 ret
