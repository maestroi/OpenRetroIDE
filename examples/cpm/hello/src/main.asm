; Original Qwen8080 CP/M example: print a greeting through BDOS fn 9, then HLT.
BDOS    EQU 5
        ORG 0100H
START:  MVI C,9
        LXI D,MSG
        CALL BDOS
        HLT
MSG:    DB 'HELLO FROM RETROIDE',13,10,'$'
        END
