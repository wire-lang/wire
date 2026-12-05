`timescale 1ns / 1ns
module past__N_1__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    wire [2:0] _t3;
    wire [2:0] _t1 = _t3;
    wire [2:0] _t2 = x;
    delay__N_1__T_u3__D_Pix _i0 (.pclk(pclk), .prst(prst), .x(_t2), .y(_t3));
    assign y = _t1;
endmodule
