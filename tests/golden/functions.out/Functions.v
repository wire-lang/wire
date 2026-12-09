// Functions  (functions.wire)
`timescale 1ns / 1ns
module Functions (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [7:0] big,
    output wire [3:0] ones,
    output wire [3:0] bits,
    output wire [7:0] mean
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [3:0] ones_t0 = {3'd0, a[0]} + {3'd0, a[1]} + {3'd0, a[2]} + {3'd0, a[3]};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [8:0] mean_t0 = ({1'b0, a} + {1'b0, b}) >> 1;
    /* verilator lint_on UNUSEDSIGNAL */
    assign big = b < a ? a : b;
    assign ones = ones_t0 + {3'd0, a[4]} + {3'd0, a[5]} + {3'd0, a[6]} + {3'd0, a[7]};
    assign bits = 4'ha;
    assign mean = mean_t0[7:0];
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
