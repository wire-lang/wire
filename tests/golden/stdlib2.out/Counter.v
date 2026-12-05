`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire en,
    input wire out_ready,
    output wire out_valid,
    output wire [7:0] out_data,
    output wire last
);
    reg [7:0] n;
    initial n = 8'd0;
    wire _t2 = en;
    wire [7:0] _t3 = n;
    wire [2:0] _t10 = n[2:0];
    wire [2:0] _t11 = 3'd7;
    wire _t12 = _t10 == _t11;
    wire _t13 = _t12 & out_ready;
    wire _t4 = _t13;
    wire _t6 = en & out_ready;
    wire [7:0] _t7 = 8'd1;
    wire [7:0] _t8 = n + _t7;
    wire [7:0] _t9 = _t6 ? _t8 : n;
    always @(posedge clk) begin
        if (rst) begin
            n <= 8'd0;
        end else begin
            n <= _t9;
        end
    end
    assign out_valid = _t2;
    assign out_data = _t3;
    assign last = _t4;
endmodule
