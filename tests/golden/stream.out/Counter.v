`timescale 1ns / 1ns
module Counter (
    input wire clk,
    input wire rst,
    input wire out_ready,
    output wire out_valid,
    output wire [7:0] out_data
);
    reg [7:0] n;
    initial n = 8'd0;
    wire _t4 = 1'd1;
    wire _t1 = _t4;
    wire [7:0] _t2 = n;
    wire [7:0] _t5 = 8'd1;
    wire [7:0] _t6 = n + _t5;
    wire [7:0] _t7 = out_ready ? _t6 : n;
    always @(posedge clk) begin
        if (rst) begin
            n <= 8'd0;
        end else begin
            n <= _t7;
        end
    end
    assign out_valid = _t1;
    assign out_data = _t2;
endmodule
