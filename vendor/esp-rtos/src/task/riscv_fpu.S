# RV32F thread code can be preempted with a live value in any of its 32 F
# registers. Each helper receives an aligned 132-byte area and a saved integer
# scratch register. These macros are expanded only for the S31 hard-float ABI.
.macro task_fp_regs op, base
    .irp idx,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        \op f\idx, (4 * \idx)(\base)
    .endr
.endm
.macro task_fp_save base, scratch
    li \scratch, 0x2000
    csrs mstatus, \scratch
    task_fp_regs fsw, \base
    frcsr \scratch
    sw \scratch, 128(\base)
.endm
.macro task_fp_restore base, scratch
    li \scratch, 0x2000
    csrs mstatus, \scratch
    task_fp_regs flw, \base
    lw \scratch, 128(\base)
    fscsr \scratch
.endm
