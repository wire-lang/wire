`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] count,
    output wire wrap
);
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t1 = c;
    wire [3:0] _t7 = 4'd15;
    wire _t8 = c == _t7;
    wire _t9 = en & _t8;
    wire _t2 = _t9;
    wire [3:0] _t4 = 4'd1;
    wire [3:0] _t5 = c + _t4;
    wire [3:0] _t6 = en ? _t5 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t6;
        end
    end
    assign count = _t1;
    assign wrap = _t2;
endmodule
