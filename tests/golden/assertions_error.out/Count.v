`timescale 1ns / 1ns
module Count (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n
);
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t1 = c;
    wire [3:0] _t3 = 4'd1;
    wire [3:0] _t4 = c + _t3;
    wire [3:0] _t5 = en ? _t4 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t5;
        end
    end
    assign n = _t1;
endmodule
