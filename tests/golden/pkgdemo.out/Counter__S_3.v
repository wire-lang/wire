`timescale 1ns / 1ns
module Counter__S_3 (
    input wire clk,
    input wire rst,
    output wire [3:0] n
);
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t0 = c;
    wire [3:0] _t2 = 4'd3;
    wire [3:0] _t3 = c + _t2;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t3;
        end
    end
    assign n = _t0;
endmodule
