`timescale 1ns / 1ns
module Counter__W_12__STEP_3 (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [11:0] count
);
    reg [11:0] c;
    initial c = 12'd0;
    wire [11:0] _t1 = c;
    wire [11:0] _t3 = 12'd3;
    wire [11:0] _t4 = c + _t3;
    wire [11:0] _t5 = en ? _t4 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 12'd0;
        end else begin
            c <= _t5;
        end
    end
    assign count = _t1;
endmodule
