`timescale 1ns / 1ns
module Delay__N_2__T_u8 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [7:0] y
);
    reg [7:0] r;
    wire [7:0] _t4;
    wire [7:0] _t1 = _t4;
    wire [7:0] _t3 = r;
    always @(posedge clk) begin
        r <= x;
    end
    Delay__N_1__T_u8 _i0 (.clk(clk), .rst(rst), .x(_t3), .y(_t4));
    assign y = _t1;
endmodule
