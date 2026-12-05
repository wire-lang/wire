`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [7:0] count
);
    reg [7:0] c;
    initial c = 8'd0;
    wire [7:0] _t1 = c;
    wire [7:0] _t3 = 8'd1;
    wire [7:0] _t4 = c + _t3;
    wire [7:0] _t5 = en ? _t4 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
        end else begin
            c <= _t5;
        end
    end
    assign count = _t1;
endmodule
