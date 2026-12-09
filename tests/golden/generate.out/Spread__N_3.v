// Spread::<3>  (generate.wire)
`timescale 1ns / 1ns
module Spread__N_3 (
    input wire [7:0] a,
    output wire [23:0] y
);
    assign y = {a + 8'd2, {a + 8'd1, a + 8'd0}};
endmodule
