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
    wire [3:0] _t1 = c;
    wire [3:0] _t12 = 4'd9;
    wire _t13 = c == _t12;
    wire _t2 = _t13;
    wire [3:0] _t4 = 4'd1;
    wire [3:0] _t5 = 4'd10;
    wire [3:0] _t6 = _t5 - _t4;
    wire _t7 = _t6 <= c;
    wire [3:0] _t8 = c - _t6;
    wire [3:0] _t9 = c + _t4;
    wire [3:0] _t10 = _t7 ? _t8 : _t9;
    wire [3:0] _t11 = en ? _t10 : c;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= _t11;
        end
    end
    assign count = _t1;
    assign done = _t2;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
