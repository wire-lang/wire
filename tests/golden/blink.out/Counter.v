`timescale 1ns / 1ns
module Counter (
    input wire clk_n,
    input wire rst_n,
    input wire en,
    output wire [3:0] count,
    output wire wrap
);
    /* verilator lint_off SYNCASYNCNET */
    reg [3:0] c;
    initial c = 4'd0;
    wire _t8 = c == 4'd15;
    wire _t10 = _t8 ? 1'd1 : 1'd0;
    wire [3:0] _t6 = c + 4'd1;
    wire [3:0] _t12 = en ? _t6 : c;
    always @(negedge clk_n or negedge rst_n) begin
        if (!rst_n) begin
            c <= 4'd0;
        end else begin
            c <= _t12;
        end
    end
    assign count = c;
    assign wrap = en ? _t10 : 1'd0;
    /* verilator lint_on SYNCASYNCNET */
endmodule
