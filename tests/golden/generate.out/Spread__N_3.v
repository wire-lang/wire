`timescale 1ns / 1ns
module Spread__N_3 (
    input wire [7:0] a,
    output wire [23:0] y
);
    wire [7:0] _t12 = a + 8'd2;
    wire [7:0] _t10 = a + 8'd1;
    wire [7:0] _t8 = a + 8'd0;
    wire [15:0] _t5 = {_t10, _t8};
    assign y = {_t12, _t5};
endmodule
