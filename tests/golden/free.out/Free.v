`timescale 1ns / 1ns
module Free (
    input wire clk,
    input wire rst,
    output wire [7:0] count
);
    reg [7:0] c;
    initial c = 8'd0;
    wire [7:0] _t0 = c;
    wire [7:0] _t2 = 8'd1;
    wire [7:0] _t3 = c + _t2;
    always @(posedge clk) begin
        if (rst) begin
            c <= 8'd0;
        end else begin
            c <= _t3;
        end
    end
    assign count = _t0;
endmodule
