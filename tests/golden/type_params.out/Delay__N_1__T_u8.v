// Delay::<1, u<8>>  (type_params.wire)
`timescale 1ns / 1ns
module Delay__N_1__T_u8 (
    input wire clk,
    input wire [7:0] x,
    output wire [7:0] y
);
    reg [7:0] r;
    always @(posedge clk) begin
        r <= x;
    end
    assign y = r;
endmodule
