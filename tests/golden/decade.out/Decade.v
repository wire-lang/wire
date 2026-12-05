`timescale 1ns / 1ns
module Decade (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [7:0] count,
    output wire done
);
    reg [7:0] c;
    initial c = 8'd0;
    wire [7:0] _t1 = c;
    wire [7:0] _t4 = 8'd9;
    wire _t5 = _t1 == _t4;
    wire _t2 = _t5;
    wire [7:0] _t6 = 8'd0;
    wire [7:0] _t7 = 8'd1;
    wire [7:0] _t8 = c + _t7;
    wire [7:0] _t9 = en ? _t8 : c;
    wire [7:0] _t10 = _t2 ? _t6 : _t9;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
        end else begin
            c <= _t10;
        end
    end
    assign count = _t1;
    assign done = _t2;
endmodule
