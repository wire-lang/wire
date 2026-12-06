`timescale 1ns / 1ns
module DecadeIndex (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] count,
    output wire done
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t6 = 4'd10 - 4'd1;
    wire _t7 = _t6 <= c;
    wire [3:0] _t8 = c - _t6;
    wire [3:0] _t9 = c + 4'd1;
    wire [3:0] _t10 = _t7 ? _t8 : _t9;
    wire [3:0] _t11 = en ? _t10 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t11;
        end
    end
    assign count = c;
    assign done = c == 4'd9;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
