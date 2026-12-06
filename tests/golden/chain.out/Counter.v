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
    wire _t8 = c == 4'd15;
    wire [3:0] _t5 = c + 4'd1;
    wire [3:0] _t6 = en ? _t5 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t6;
        end
    end
    assign count = c;
    assign wrap = en & _t8;
endmodule
